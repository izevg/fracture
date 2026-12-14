use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::error::{CommandFailureKind, OsProxyError};

const UNIX_BIN_ALLOWLIST: &[&str] = &["/usr/sbin", "/sbin", "/usr/bin", "/bin"];

/// Upper bound for any OS networking utility (`networksetup`, `netsh`, `ip`, `route`, `resolvectl`).
/// Prevents a hung OS tool from holding adapter/tunnel locks and wedging the service actor forever.
pub const OS_PROCESS_TIMEOUT: Duration = Duration::from_secs(15);

const POLL_INTERVAL: Duration = Duration::from_millis(10);
const KILL_REAP_BUDGET: Duration = Duration::from_millis(500);
const PIPE_DRAIN_AFTER_TIMEOUT: Duration = Duration::from_millis(150);
const PIPE_DRAIN_AFTER_EXIT: Duration = Duration::from_secs(2);
#[cfg(unix)]
const PIPE_POLL_SLICE_MS: libc::c_int = 50;
#[cfg(windows)]
const WINDOWS_PIPE_POLL_SLICE: Duration = Duration::from_millis(20);

pub fn run_os_process(program: &str, args: &[&str]) -> Result<String, OsProxyError> {
    run_os_process_with_timeout(program, args, OS_PROCESS_TIMEOUT)
}

pub fn run_os_process_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
) -> Result<String, OsProxyError> {
    run_os_process_with_budgets(
        program,
        args,
        timeout,
        PIPE_DRAIN_AFTER_TIMEOUT,
        PIPE_DRAIN_AFTER_EXIT,
    )
}

fn run_os_process_with_budgets(
    program: &str,
    args: &[&str],
    timeout: Duration,
    timeout_drain_budget: Duration,
    exit_drain_budget: Duration,
) -> Result<String, OsProxyError> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            OsProxyError::command(
                program,
                CommandFailureKind::Spawn,
                format!("failed to spawn {program}: {error}"),
                String::new(),
            )
        })?;

    // Drain stdout and stderr concurrently so large outputs never block the child on a full pipe.
    let stdout_reader = child.stdout.take().map(spawn_pipe_reader);
    let stderr_reader = child.stderr.take().map(spawn_pipe_reader);

    let status = match wait_for_exit(&mut child, timeout) {
        WaitOutcome::Exited(status) => status,
        WaitOutcome::TimedOut => {
            terminate_and_reap(child);
            let stdout = drain_pipe_best_effort(stdout_reader, timeout_drain_budget);
            let stderr = drain_pipe_best_effort(stderr_reader, timeout_drain_budget);
            return Err(OsProxyError::command(
                program,
                CommandFailureKind::Timeout,
                format!(
                    "{program} {} timed out after {}ms",
                    args.join(" "),
                    timeout.as_millis()
                ),
                stderr,
            )
            .with_stdout(stdout));
        }
        WaitOutcome::Error(error) => {
            terminate_and_reap(child);
            let _ = drain_pipe_best_effort(stdout_reader, timeout_drain_budget);
            let _ = drain_pipe_best_effort(stderr_reader, timeout_drain_budget);
            return Err(OsProxyError::command(
                program,
                CommandFailureKind::Spawn,
                format!("failed while waiting for {program}: {error}"),
                String::new(),
            ));
        }
    };

    let stdout_res = drain_pipe_checked(stdout_reader, exit_drain_budget, program, "stdout");
    let stderr_res = drain_pipe_checked(stderr_reader, exit_drain_budget, program, "stderr");
    let stdout = stdout_res?;
    let stderr = stderr_res?;

    if !status.success() {
        let code = status.code().unwrap_or(-1);
        return Err(OsProxyError::command(
            program,
            CommandFailureKind::Exited(code),
            format!(
                "{program} {} exited with {code}: {}",
                args.join(" "),
                stderr.trim()
            ),
            stderr,
        )
        .with_stdout(stdout));
    }

    Ok(stdout)
}

enum WaitOutcome {
    Exited(ExitStatus),
    TimedOut,
    Error(std::io::Error),
}

fn wait_for_exit(child: &mut Child, timeout: Duration) -> WaitOutcome {
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return WaitOutcome::Exited(status),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    return WaitOutcome::TimedOut;
                }
                std::thread::sleep(POLL_INTERVAL.min(deadline - now));
            }
            Err(error) => return WaitOutcome::Error(error),
        }
    }
}

trait ReapableChild: Sized + Send + 'static {
    fn try_reap(&mut self) -> std::io::Result<bool>;
    fn wait_reap(&mut self) -> std::io::Result<()>;
}

fn wait_until_reaped<F>(mut wait_once: F) -> std::io::Result<()>
where
    F: FnMut() -> std::io::Result<()>,
{
    loop {
        match wait_once() {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) if is_already_reaped_error(&error) => return Ok(()),
            Err(error) => return Err(error),
        }
    }
}

impl ReapableChild for Child {
    fn try_reap(&mut self) -> std::io::Result<bool> {
        self.try_wait().map(|status| status.is_some())
    }

    fn wait_reap(&mut self) -> std::io::Result<()> {
        wait_until_reaped(|| self.wait().map(|_| ()))
    }
}

#[cfg(unix)]
fn is_already_reaped_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::InvalidInput || error.raw_os_error() == Some(libc::ECHILD)
}

#[cfg(not(unix))]
fn is_already_reaped_error(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::InvalidInput
}

fn is_collected(outcome: std::io::Result<bool>) -> bool {
    matches!(outcome, Ok(true)) || matches!(outcome, Err(ref e) if is_already_reaped_error(e))
}

fn reap_with_budget<C: ReapableChild, Spawn: FnOnce(C) -> Result<(), C>>(
    mut child: C,
    budget: Duration,
    spawn_reaper: Spawn,
) -> std::io::Result<()> {
    let deadline = Instant::now() + budget;
    loop {
        if is_collected(child.try_reap()) {
            return Ok(());
        }
        let now = Instant::now();
        if now >= deadline {
            return spawn_reaper(child).or_else(|mut c| c.wait_reap());
        }
        std::thread::sleep(POLL_INTERVAL.min(deadline - now));
    }
}

fn spawn_background_reaper<C: ReapableChild>(child: C) -> Result<(), C> {
    let child_arc = Arc::new(std::sync::Mutex::new(Some(child)));
    let worker_arc = Arc::clone(&child_arc);
    let spawned = std::thread::Builder::new()
        .name("os-child-reaper".into())
        .spawn(move || {
            let owned = worker_arc.lock().unwrap_or_else(|p| p.into_inner()).take();
            if let Some(mut owned) = owned {
                if let Err(error) = owned.wait_reap() {
                    tracing::error!(%error, "background OS child reaper failed");
                }
            }
        });
    if spawned.is_ok() {
        return Ok(());
    }
    let recovered = child_arc.lock().unwrap_or_else(|p| p.into_inner()).take();
    recovered.map_or(Ok(()), Err)
}

fn terminate_and_reap(mut child: Child) {
    let _ = child.kill();
    if let Err(error) = reap_with_budget(child, KILL_REAP_BUDGET, spawn_background_reaper) {
        tracing::error!(%error, "failed to reap timed-out OS child process");
    }
}

#[cfg(test)]
struct ReaderMetrics {
    started: std::sync::atomic::AtomicUsize,
    active: std::sync::atomic::AtomicUsize,
}

#[cfg(test)]
thread_local! {
    static TEST_READER_METRICS: std::cell::RefCell<Option<Arc<ReaderMetrics>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
struct ActiveReaderGuard(Option<Arc<ReaderMetrics>>);

#[cfg(test)]
impl ActiveReaderGuard {
    fn capture() -> Self {
        let metrics = TEST_READER_METRICS.with(|slot| slot.borrow().clone());
        if let Some(ref metrics) = metrics {
            metrics.started.fetch_add(1, Ordering::SeqCst);
            metrics.active.fetch_add(1, Ordering::SeqCst);
        }
        Self(metrics)
    }
}

#[cfg(test)]
impl Drop for ActiveReaderGuard {
    fn drop(&mut self) {
        if let Some(ref metrics) = self.0 {
            metrics.active.fetch_sub(1, Ordering::SeqCst);
        }
    }
}

struct PipeReaderHandle {
    rx: mpsc::Receiver<std::io::Result<String>>,
    cancel: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PipeReaderHandle {
    fn stop_and_join(&mut self) {
        self.cancel.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }

    fn cancel_and_finish(mut self) -> Option<std::io::Result<String>> {
        self.stop_and_join();
        self.rx.try_recv().ok()
    }
}

impl Drop for PipeReaderHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

enum PipePoll {
    /// Positive byte budget to read, or `0` when the peer closed the pipe.
    Ready(usize),
    Wait,
}

fn spawn_pipe_worker<F>(work: F) -> PipeReaderHandle
where
    F: FnOnce(&AtomicBool) -> std::io::Result<String> + Send + 'static,
{
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let reader_cancel = Arc::clone(&cancel);
    #[cfg(test)]
    let guard = ActiveReaderGuard::capture();
    let thread = std::thread::spawn(move || {
        #[cfg(test)]
        let _guard = guard;
        let _ = tx.send(work(&reader_cancel));
    });
    PipeReaderHandle {
        rx,
        cancel,
        thread: Some(thread),
    }
}

fn read_non_interrupted<R: Read>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<Option<usize>> {
    match reader.read(buf) {
        Ok(n) => Ok(Some(n)),
        Err(err) if err.kind() == std::io::ErrorKind::Interrupted => Ok(None),
        Err(err) => Err(err),
    }
}

fn read_pipe_loop<R: Read, Poll: FnMut() -> std::io::Result<PipePoll>>(
    mut reader: R,
    cancel: &AtomicBool,
    mut poll_ready: Poll,
) -> std::io::Result<String> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    while !cancel.load(Ordering::Acquire) {
        let max_bytes = match poll_ready()? {
            PipePoll::Wait => continue,
            PipePoll::Ready(0) => break,
            PipePoll::Ready(limit) => limit.min(chunk.len()),
        };
        match read_non_interrupted(&mut reader, &mut chunk[..max_bytes])? {
            Some(0) => break,
            Some(n) => buf.extend_from_slice(&chunk[..n]),
            None => {}
        }
    }
    Ok(String::from_utf8_lossy(&buf).into_owned())
}

#[cfg(unix)]
fn spawn_pipe_reader<R: Read + std::os::unix::io::AsRawFd + Send + 'static>(
    reader: R,
) -> PipeReaderHandle {
    spawn_pipe_worker(move |cancel| {
        let fd = reader.as_raw_fd();
        read_pipe_loop(reader, cancel, || poll_unix_fd(fd))
    })
}

#[cfg(unix)]
fn poll_unix_fd(fd: libc::c_int) -> std::io::Result<PipePoll> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` points to one valid `pollfd` struct for the duration of `poll`.
    let rc = unsafe { libc::poll(&mut pfd, 1, PIPE_POLL_SLICE_MS) };
    if rc == 0 {
        return Ok(PipePoll::Wait);
    }
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        return if err.kind() == std::io::ErrorKind::Interrupted {
            Ok(PipePoll::Wait)
        } else {
            Err(err)
        };
    }
    if pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
        Ok(PipePoll::Ready(4096))
    } else {
        Ok(PipePoll::Wait)
    }
}

#[cfg(windows)]
fn spawn_pipe_reader<R: Read + std::os::windows::io::AsRawHandle + Send + 'static>(
    reader: R,
) -> PipeReaderHandle {
    spawn_pipe_worker(move |cancel| {
        let handle = reader.as_raw_handle();
        read_pipe_loop(reader, cancel, || poll_windows_pipe(handle))
    })
}

#[cfg(windows)]
fn poll_windows_pipe(handle: std::os::windows::io::RawHandle) -> std::io::Result<PipePoll> {
    use windows::Win32::Foundation::{ERROR_BROKEN_PIPE, HANDLE};
    use windows::Win32::System::Pipes::PeekNamedPipe;

    let mut available: u32 = 0;
    // SAFETY: `handle` is an open pipe read handle owned by the caller for the call duration.
    let result =
        unsafe { PeekNamedPipe(HANDLE(handle), None, 0, None, Some(&mut available), None) };
    match result {
        Ok(()) if available > 0 => Ok(PipePoll::Ready(available as usize)),
        Ok(()) => {
            std::thread::sleep(WINDOWS_PIPE_POLL_SLICE);
            Ok(PipePoll::Wait)
        }
        Err(err) if err.code() == ERROR_BROKEN_PIPE.to_hresult() => Ok(PipePoll::Ready(0)),
        Err(err) => Err(std::io::Error::other(err)),
    }
}

fn drain_pipe_best_effort(handle: Option<PipeReaderHandle>, budget: Duration) -> String {
    let Some(handle) = handle else {
        return String::new();
    };
    match handle.rx.recv_timeout(budget) {
        Ok(outcome) => outcome.unwrap_or_default(),
        Err(_) => handle
            .cancel_and_finish()
            .and_then(Result::ok)
            .unwrap_or_default(),
    }
}

fn drain_pipe_checked(
    handle: Option<PipeReaderHandle>,
    budget: Duration,
    program: &str,
    stream: &str,
) -> Result<String, OsProxyError> {
    let Some(handle) = handle else {
        return Ok(String::new());
    };
    match handle.rx.recv_timeout(budget) {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(error)) => Err(OsProxyError::command(
            program,
            CommandFailureKind::Spawn,
            format!("failed to read {stream} from {program}: {error}"),
            String::new(),
        )),
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = handle.cancel_and_finish();
            Err(OsProxyError::command(
                program,
                CommandFailureKind::Timeout,
                format!("{program} {stream} remained open after process exit"),
                String::new(),
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => Err(OsProxyError::command(
            program,
            CommandFailureKind::Spawn,
            format!("{stream} reader for {program} terminated unexpectedly"),
            String::new(),
        )),
    }
}

pub fn resolve_allowed_binary(name: &str) -> Result<String, OsProxyError> {
    let path = Path::new(name);
    if path.is_absolute() {
        return Ok(name.to_string());
    }

    for dir in UNIX_BIN_ALLOWLIST {
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() {
            return Ok(candidate.to_string_lossy().into_owned());
        }
    }

    Err(OsProxyError::command(
        name,
        CommandFailureKind::Spawn,
        format!("{name} not found in allowlist /usr/sbin:/sbin:/usr/bin:/bin"),
        String::new(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn resolve_keeps_absolute_path() {
        assert_eq!(
            resolve_allowed_binary("/usr/sbin/ip").unwrap(),
            "/usr/sbin/ip"
        );
    }

    #[test]
    fn resolve_missing_relative_is_spawn() {
        let error = resolve_allowed_binary("fracture-no-such-bin").unwrap_err();
        assert_eq!(
            error.route_error_kind(),
            Some(crate::error::RouteErrorKind::SpawnFailed)
        );
        assert!(!error.command_ran());
    }

    #[cfg(unix)]
    #[test]
    fn hung_process_is_killed_and_reaped_on_timeout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("child.pid");
        let script = format!("echo $$ > \"{}\"; exec /bin/sleep 30", pid_file.display());
        let started = Instant::now();

        let error =
            run_os_process_with_timeout("/bin/sh", &["-c", &script], Duration::from_millis(300))
                .expect_err("hung process must time out");

        let raw_pid = std::fs::read_to_string(&pid_file).expect("child must write pid file");
        let pid = raw_pid.trim();
        let probe = Command::new("/bin/kill")
            .args(["-0", pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("probe timed-out child pid");

        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(
            matches!(
                error,
                OsProxyError::Command {
                    kind: CommandFailureKind::Timeout,
                    ..
                }
            ),
            "unexpected error: {error:?}"
        );
        assert!(!pid.is_empty(), "pid file must contain child pid");
        assert!(
            !probe.success(),
            "timed-out child process {pid} must be terminated"
        );
    }

    fn with_reader_metrics<T>(f: impl FnOnce() -> T) -> (T, usize, usize) {
        let metrics = Arc::new(ReaderMetrics {
            started: std::sync::atomic::AtomicUsize::new(0),
            active: std::sync::atomic::AtomicUsize::new(0),
        });
        TEST_READER_METRICS.with(|slot| *slot.borrow_mut() = Some(Arc::clone(&metrics)));
        let result = f();
        TEST_READER_METRICS.with(|slot| *slot.borrow_mut() = None);
        (
            result,
            metrics.started.load(Ordering::SeqCst),
            metrics.active.load(Ordering::SeqCst),
        )
    }

    #[cfg(unix)]
    struct UnixPidCleanupGuard(std::path::PathBuf);

    #[cfg(unix)]
    impl Drop for UnixPidCleanupGuard {
        fn drop(&mut self) {
            if let Ok(raw) = std::fs::read_to_string(&self.0) {
                let pid = raw.trim();
                if !pid.is_empty() {
                    let _ = Command::new("/bin/kill")
                        .args(["-9", pid])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
        }
    }

    #[cfg(unix)]
    fn unix_pid_alive(pid_file: &Path) -> bool {
        let raw = std::fs::read_to_string(pid_file).expect("descendant pid file must exist");
        let pid = raw.trim();
        Command::new("/bin/kill")
            .args(["-0", pid])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("kill -0")
            .success()
    }

    #[cfg(unix)]
    #[test]
    fn inherited_pipe_descendant_cancels_both_readers_on_timeout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let desc_pid_file = dir.path().join("desc.pid");
        let _cleanup = UnixPidCleanupGuard(desc_pid_file.clone());
        let script = format!(
            "(/bin/sh -c 'echo $$ > \"{}\"; exec /bin/sleep 10') & exec /bin/sleep 30",
            desc_pid_file.display()
        );
        let started_at = Instant::now();

        let (outcome, started_readers, active_readers) = with_reader_metrics(|| {
            run_os_process_with_budgets(
                "/bin/sh",
                &["-c", &script],
                Duration::from_millis(120),
                Duration::from_millis(60),
                Duration::from_millis(60),
            )
        });
        let elapsed = started_at.elapsed();
        let descendant_still_holding_pipes = unix_pid_alive(&desc_pid_file);
        let error = outcome.expect_err("timed-out process with background descendant must fail");

        assert!(elapsed < Duration::from_millis(750), "elapsed={elapsed:?}");
        assert!(descendant_still_holding_pipes);
        assert_eq!(started_readers, 2);
        assert_eq!(active_readers, 0);
        assert!(matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ..
            }
        ));
    }

    #[cfg(unix)]
    #[test]
    fn normal_exit_with_both_pipes_inherited_cancels_both_readers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let desc_pid_file = dir.path().join("desc.pid");
        let _cleanup = UnixPidCleanupGuard(desc_pid_file.clone());
        let script = format!(
            "(/bin/sh -c 'echo $$ > \"{}\"; exec /bin/sleep 10') & exit 0",
            desc_pid_file.display()
        );
        let started_at = Instant::now();

        let (outcome, started_readers, active_readers) = with_reader_metrics(|| {
            run_os_process_with_budgets(
                "/bin/sh",
                &["-c", &script],
                Duration::from_secs(2),
                Duration::from_millis(60),
                Duration::from_millis(120),
            )
        });
        let elapsed = started_at.elapsed();
        let descendant_still_holding_pipes = unix_pid_alive(&desc_pid_file);
        let error =
            outcome.expect_err("normal exit with inherited stdout and stderr must time out");

        assert!(elapsed < Duration::from_millis(750), "elapsed={elapsed:?}");
        assert!(descendant_still_holding_pipes);
        assert_eq!(started_readers, 2);
        assert_eq!(active_readers, 0);
        assert!(matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ..
            }
        ));
    }

    #[cfg(windows)]
    struct WindowsPidCleanupGuard(std::path::PathBuf);

    #[cfg(windows)]
    impl Drop for WindowsPidCleanupGuard {
        fn drop(&mut self) {
            if let Ok(raw) = std::fs::read_to_string(&self.0) {
                let pid = raw.trim();
                if !pid.is_empty() {
                    let _ = Command::new("taskkill")
                        .args(["/F", "/PID", pid])
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .status();
                }
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_inherited_pipe_descendant_cancels_both_readers_on_timeout() {
        let dir = tempfile::tempdir().expect("tempdir");
        let desc_pid_file = dir.path().join("desc.pid");
        let _cleanup = WindowsPidCleanupGuard(desc_pid_file.clone());
        // Spawn a background descendant inheriting BOTH stdout and stderr (no >nul redirection)
        // for 10s, then wait in the parent so timeout triggers cancellation before natural EOF.
        let ps = format!(
            "$p = Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 10' -NoNewWindow -PassThru; Set-Content -Path '{}' -Value $p.Id; Start-Sleep -Seconds 20",
            desc_pid_file.display()
        );
        let started_at = Instant::now();

        let (outcome, started_readers, active_readers) = with_reader_metrics(|| {
            run_os_process_with_budgets(
                "powershell",
                &["-NoProfile", "-Command", &ps],
                Duration::from_millis(600),
                Duration::from_millis(120),
                Duration::from_millis(120),
            )
        });
        let elapsed = started_at.elapsed();
        let error = outcome.expect_err("windows timed-out process with descendant must fail");

        assert!(elapsed < Duration::from_secs(3), "elapsed={elapsed:?}");
        assert_eq!(started_readers, 2);
        assert_eq!(active_readers, 0);
        assert!(matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ..
            }
        ));
    }

    #[cfg(windows)]
    #[test]
    fn windows_normal_exit_with_both_pipes_inherited_cancels_both_readers() {
        let dir = tempfile::tempdir().expect("tempdir");
        let desc_pid_file = dir.path().join("desc.pid");
        let _cleanup = WindowsPidCleanupGuard(desc_pid_file.clone());
        let ps = format!(
            "$p = Start-Process -FilePath powershell -ArgumentList '-NoProfile','-Command','Start-Sleep -Seconds 10' -NoNewWindow -PassThru; Set-Content -Path '{}' -Value $p.Id; exit 0",
            desc_pid_file.display()
        );
        let started_at = Instant::now();

        let (outcome, started_readers, active_readers) = with_reader_metrics(|| {
            run_os_process_with_budgets(
                "powershell",
                &["-NoProfile", "-Command", &ps],
                Duration::from_secs(5),
                Duration::from_millis(120),
                Duration::from_millis(150),
            )
        });
        let elapsed = started_at.elapsed();
        let error =
            outcome.expect_err("windows normal exit with inherited pipes must time out cleanly");

        assert!(elapsed < Duration::from_secs(3), "elapsed={elapsed:?}");
        assert_eq!(started_readers, 2);
        assert_eq!(active_readers, 0);
        assert!(matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ..
            }
        ));
    }

    struct ScriptedChild {
        outcomes: std::collections::VecDeque<std::io::Result<bool>>,
        wait_outcome: Option<std::io::Result<()>>,
        observed_calls: Arc<std::sync::atomic::AtomicUsize>,
        waited: Arc<AtomicBool>,
    }

    impl ReapableChild for ScriptedChild {
        fn try_reap(&mut self) -> std::io::Result<bool> {
            self.observed_calls.fetch_add(1, Ordering::SeqCst);
            self.outcomes.pop_front().unwrap_or(Ok(false))
        }

        fn wait_reap(&mut self) -> std::io::Result<()> {
            self.waited.store(true, Ordering::SeqCst);
            self.wait_outcome.take().unwrap_or(Ok(()))
        }
    }

    #[test]
    fn reap_with_budget_collects_child_after_delayed_exit() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let waited = Arc::new(AtomicBool::new(false));
        let mut spawn_called = false;
        let child = ScriptedChild {
            outcomes: std::collections::VecDeque::from([Ok(false), Ok(false), Ok(true)]),
            wait_outcome: None,
            observed_calls: Arc::clone(&calls),
            waited: Arc::clone(&waited),
        };

        let result = reap_with_budget(child, Duration::from_millis(200), |c| {
            spawn_called = true;
            Err(c)
        });

        assert!(result.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 3);
        assert!(!spawn_called);
        assert!(!waited.load(Ordering::SeqCst));
    }

    #[test]
    fn reap_with_budget_retries_transient_error_until_collected() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let waited = Arc::new(AtomicBool::new(false));
        let mut spawn_called = false;
        let child = ScriptedChild {
            outcomes: std::collections::VecDeque::from([
                Err(std::io::Error::new(
                    std::io::ErrorKind::Interrupted,
                    "EINTR",
                )),
                Ok(true),
            ]),
            wait_outcome: None,
            observed_calls: Arc::clone(&calls),
            waited: Arc::clone(&waited),
        };

        let result = reap_with_budget(child, Duration::from_millis(200), |c| {
            spawn_called = true;
            Err(c)
        });

        assert!(result.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        assert!(!spawn_called);
        assert!(!waited.load(Ordering::SeqCst));
    }

    #[test]
    fn reap_with_budget_stops_immediately_when_child_is_already_reaped() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let waited = Arc::new(AtomicBool::new(false));
        let mut spawn_called = false;
        let child = ScriptedChild {
            outcomes: std::collections::VecDeque::from([Err(std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "already reaped",
            ))]),
            wait_outcome: None,
            observed_calls: Arc::clone(&calls),
            waited: Arc::clone(&waited),
        };

        let result = reap_with_budget(child, Duration::from_millis(200), |c| {
            spawn_called = true;
            Err(c)
        });

        assert!(result.is_ok());
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert!(!spawn_called);
        assert!(!waited.load(Ordering::SeqCst));
    }

    #[test]
    fn reap_with_budget_surfaces_unexpected_error_from_blocking_wait_fallback() {
        let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let waited = Arc::new(AtomicBool::new(false));
        let mut spawn_attempted = false;
        let child = ScriptedChild {
            outcomes: std::collections::VecDeque::new(),
            wait_outcome: Some(Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "wait failed",
            ))),
            observed_calls: Arc::clone(&calls),
            waited: Arc::clone(&waited),
        };

        let error = reap_with_budget(child, Duration::from_millis(20), |unspawned| {
            spawn_attempted = true;
            Err(unspawned)
        })
        .expect_err("unexpected fallback wait error must surface");

        assert!(spawn_attempted);
        assert!(waited.load(Ordering::SeqCst));
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn wait_until_reaped_retries_interrupted_and_succeeds() {
        let mut outcomes = std::collections::VecDeque::from([
            Err(std::io::Error::new(
                std::io::ErrorKind::Interrupted,
                "EINTR",
            )),
            Ok(()),
        ]);
        let mut calls = 0usize;

        let result = wait_until_reaped(|| {
            calls += 1;
            outcomes.pop_front().expect("queued wait outcome")
        });

        assert!(result.is_ok());
        assert_eq!(calls, 2);
    }

    #[cfg(unix)]
    #[test]
    fn wait_until_reaped_treats_raw_unix_echild_as_collected() {
        let mut calls = 0usize;

        let result = wait_until_reaped(|| {
            calls += 1;
            Err(std::io::Error::from_raw_os_error(libc::ECHILD))
        });

        assert!(result.is_ok());
        assert_eq!(calls, 1);
    }

    #[test]
    fn wait_until_reaped_surfaces_unexpected_terminal_wait_error() {
        let mut calls = 0usize;

        let error = wait_until_reaped(|| {
            calls += 1;
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "EACCES",
            ))
        })
        .expect_err("unexpected wait error must propagate");

        assert_eq!(calls, 1);
        assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
    }

    #[cfg(unix)]
    #[test]
    fn dual_pipe_output_drains_large_stdout_and_stderr_without_deadlock() {
        let script =
            "i=0; while [ $i -lt 4000 ]; do echo out-$i; echo err-$i >&2; i=$((i+1)); done";

        let stdout =
            run_os_process_with_timeout("/bin/sh", &["-c", script], Duration::from_secs(5))
                .expect("large dual-pipe output must not deadlock");

        assert!(stdout.contains("out-0\n"));
        assert!(stdout.contains("out-3999\n"));
    }
}
