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

pub fn run_os_process(program: &str, args: &[&str]) -> Result<String, OsProxyError> {
    run_os_process_with_timeout(program, args, OS_PROCESS_TIMEOUT)
}

pub fn run_os_process_with_timeout(
    program: &str,
    args: &[&str],
    timeout: Duration,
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
            let stdout = drain_pipe_best_effort(stdout_reader, PIPE_DRAIN_AFTER_TIMEOUT);
            let stderr = drain_pipe_best_effort(stderr_reader, PIPE_DRAIN_AFTER_TIMEOUT);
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
            let _ = drain_pipe_best_effort(stdout_reader, PIPE_DRAIN_AFTER_TIMEOUT);
            let _ = drain_pipe_best_effort(stderr_reader, PIPE_DRAIN_AFTER_TIMEOUT);
            return Err(OsProxyError::command(
                program,
                CommandFailureKind::Spawn,
                format!("failed while waiting for {program}: {error}"),
                String::new(),
            ));
        }
    };

    let stdout = drain_pipe_checked(stdout_reader, PIPE_DRAIN_AFTER_EXIT, program, "stdout")?;
    let stderr = drain_pipe_checked(stderr_reader, PIPE_DRAIN_AFTER_EXIT, program, "stderr")?;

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

fn terminate_and_reap(mut child: Child) {
    let _ = child.kill();
    let deadline = Instant::now() + KILL_REAP_BUDGET;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    // Hand off to a dedicated reaper so a slow kernel teardown never leaves a zombie.
                    let _ = std::thread::Builder::new()
                        .name("os-child-reaper".into())
                        .spawn(move || {
                            let _ = child.wait();
                        });
                    return;
                }
                std::thread::sleep(POLL_INTERVAL.min(deadline - now));
            }
        }
    }
}

struct PipeReaderHandle {
    rx: mpsc::Receiver<std::io::Result<String>>,
    cancel: Arc<AtomicBool>,
    thread: JoinHandle<()>,
}

#[cfg(unix)]
impl PipeReaderHandle {
    fn cancel_and_finish(self) -> Option<std::io::Result<String>> {
        self.cancel.store(true, Ordering::Release);
        let _ = self.thread.join();
        self.rx.try_recv().ok()
    }
}

#[cfg(not(unix))]
impl PipeReaderHandle {
    fn cancel_and_finish(self) -> Option<std::io::Result<String>> {
        self.cancel.store(true, Ordering::Release);
        let _ = self.thread;
        self.rx.try_recv().ok()
    }
}

#[cfg(unix)]
fn spawn_pipe_reader<R: Read + std::os::unix::io::AsRawFd + Send + 'static>(
    reader: R,
) -> PipeReaderHandle {
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let reader_cancel = Arc::clone(&cancel);
    let thread = std::thread::spawn(move || {
        let outcome = read_pipe_unix(reader, &reader_cancel);
        let _ = tx.send(outcome);
    });
    PipeReaderHandle { rx, cancel, thread }
}

#[cfg(unix)]
enum PollState {
    Ready,
    Timeout,
}

#[cfg(unix)]
fn poll_fd_ready(fd: libc::c_int) -> std::io::Result<PollState> {
    let mut pfd = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: `pfd` points to one valid `pollfd` struct for the duration of `poll`.
    let rc = unsafe { libc::poll(&mut pfd, 1, PIPE_POLL_SLICE_MS) };
    if rc == 0 {
        return Ok(PollState::Timeout);
    }
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        return if err.kind() == std::io::ErrorKind::Interrupted {
            Ok(PollState::Timeout)
        } else {
            Err(err)
        };
    }
    if pfd.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0 {
        Ok(PollState::Ready)
    } else {
        Ok(PollState::Timeout)
    }
}

#[cfg(unix)]
fn read_pipe_unix<R: Read + std::os::unix::io::AsRawFd>(
    mut reader: R,
    cancel: &AtomicBool,
) -> std::io::Result<String> {
    let fd = reader.as_raw_fd();
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(String::from_utf8_lossy(&buf).into_owned());
        }
        if matches!(poll_fd_ready(fd)?, PollState::Timeout) {
            continue;
        }
        match reader.read(&mut chunk) {
            Ok(0) => return Ok(String::from_utf8_lossy(&buf).into_owned()),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(err) => return Err(err),
        }
    }
}

#[cfg(not(unix))]
fn spawn_pipe_reader<R: Read + Send + 'static>(mut reader: R) -> PipeReaderHandle {
    let (tx, rx) = mpsc::sync_channel(1);
    let cancel = Arc::new(AtomicBool::new(false));
    let reader_cancel = Arc::clone(&cancel);
    let thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 4096];
        let outcome = loop {
            if reader_cancel.load(Ordering::Acquire) {
                break Ok(String::from_utf8_lossy(&buf).into_owned());
            }
            match reader.read(&mut chunk) {
                Ok(0) => break Ok(String::from_utf8_lossy(&buf).into_owned()),
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => break Err(err),
            }
        };
        let _ = tx.send(outcome);
    });
    PipeReaderHandle { rx, cancel, thread }
}

fn drain_pipe_best_effort(handle: Option<PipeReaderHandle>, budget: Duration) -> String {
    let Some(handle) = handle else {
        return String::new();
    };
    match handle.rx.recv_timeout(budget) {
        Ok(outcome) => {
            let _ = handle.thread.join();
            outcome.unwrap_or_default()
        }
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
        Ok(Ok(text)) => {
            let _ = handle.thread.join();
            Ok(text)
        }
        Ok(Err(error)) => {
            let _ = handle.thread.join();
            Err(OsProxyError::command(
                program,
                CommandFailureKind::Spawn,
                format!("failed to read {stream} from {program}: {error}"),
                String::new(),
            ))
        }
        Err(mpsc::RecvTimeoutError::Timeout) => {
            let _ = handle.cancel_and_finish();
            Err(OsProxyError::command(
                program,
                CommandFailureKind::Timeout,
                format!("{program} {stream} remained open after process exit"),
                String::new(),
            ))
        }
        Err(mpsc::RecvTimeoutError::Disconnected) => {
            let _ = handle.thread.join();
            Err(OsProxyError::command(
                program,
                CommandFailureKind::Spawn,
                format!("{stream} reader for {program} terminated unexpectedly"),
                String::new(),
            ))
        }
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

    #[cfg(unix)]
    #[test]
    fn inherited_pipe_descendant_cancels_reader_and_returns_promptly() {
        let started = Instant::now();

        let error = run_os_process_with_timeout(
            "/bin/sh",
            &["-c", "/bin/sleep 3 & /bin/sleep 30"],
            Duration::from_millis(80),
        )
        .expect_err("timed-out process with background descendant must still return");

        assert!(started.elapsed() < Duration::from_secs(2));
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
