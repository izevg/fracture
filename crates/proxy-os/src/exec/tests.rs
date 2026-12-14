use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::pipe::{PipeExit, ReaderMetrics, TEST_READER_METRICS};
use super::*;

struct ReaderSnapshot {
    started: usize,
    active: usize,
    stdout_exit: Option<PipeExit>,
    stderr_exit: Option<PipeExit>,
}

fn with_reader_metrics<T>(f: impl FnOnce() -> T) -> (T, ReaderSnapshot) {
    let metrics = Arc::new(ReaderMetrics {
        started: AtomicUsize::new(0),
        active: AtomicUsize::new(0),
        stdout_exit: Mutex::new(None),
        stderr_exit: Mutex::new(None),
    });
    TEST_READER_METRICS.with(|slot| *slot.borrow_mut() = Some(Arc::clone(&metrics)));
    let result = f();
    TEST_READER_METRICS.with(|slot| *slot.borrow_mut() = None);
    let snapshot = ReaderSnapshot {
        started: metrics.started.load(Ordering::SeqCst),
        active: metrics.active.load(Ordering::SeqCst),
        stdout_exit: *metrics.stdout_exit.lock().unwrap(),
        stderr_exit: *metrics.stderr_exit.lock().unwrap(),
    };
    (result, snapshot)
}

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
struct UnixPidCleanupGuard {
    pid_file: std::path::PathBuf,
    tmp_file: std::path::PathBuf,
}

#[cfg(unix)]
impl Drop for UnixPidCleanupGuard {
    fn drop(&mut self) {
        for path in [&self.pid_file, &self.tmp_file] {
            if let Ok(raw) = std::fs::read_to_string(path) {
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
fn unix_handshake_script(pid_file: &Path, tmp_file: &Path, parent_action: &str) -> String {
    format!(
        "(/bin/sh -c 'echo $$ > \"{tmp}\" && mv \"{tmp}\" \"{pid}\" && exec /bin/sleep 10') & \
         until [ -f \"{pid}\" ]; do /bin/sleep 0.01; done; \
         echo READY; \
         {parent_action}",
        tmp = tmp_file.display(),
        pid = pid_file.display(),
    )
}

#[cfg(unix)]
#[test]
fn inherited_pipe_descendant_cancels_both_readers_on_timeout() {
    let dir = tempfile::tempdir().expect("tempdir");
    let desc_pid_file = dir.path().join("desc.pid");
    let desc_tmp_file = dir.path().join("desc.pid.tmp");
    let _cleanup = UnixPidCleanupGuard {
        pid_file: desc_pid_file.clone(),
        tmp_file: desc_tmp_file.clone(),
    };
    let script = unix_handshake_script(&desc_pid_file, &desc_tmp_file, "exec /bin/sleep 30");
    let started_at = Instant::now();

    let (outcome, metrics) = with_reader_metrics(|| {
        run_os_process_with_budgets(
            "/bin/sh",
            &["-c", &script],
            Duration::from_millis(600),
            Duration::from_millis(120),
            Duration::from_millis(60),
        )
    });
    let elapsed = started_at.elapsed();
    let descendant_alive = unix_pid_alive(&desc_pid_file);
    let error = outcome.expect_err("timed-out process with background descendant must fail");

    assert!(elapsed < Duration::from_millis(2000), "elapsed={elapsed:?}");
    assert!(descendant_alive);
    assert_eq!(metrics.started, 2);
    assert_eq!(metrics.active, 0);
    assert_eq!(metrics.stdout_exit, Some(PipeExit::Cancelled));
    assert_eq!(metrics.stderr_exit, Some(PipeExit::Cancelled));
    assert!(
        matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ref detail,
                ref stdout,
                ..
            } if detail.contains("timed out after") && stdout.contains("READY")
        ),
        "unexpected error: {error:?}"
    );
}

#[cfg(unix)]
#[test]
fn normal_exit_with_both_pipes_inherited_cancels_both_readers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let desc_pid_file = dir.path().join("desc.pid");
    let desc_tmp_file = dir.path().join("desc.pid.tmp");
    let _cleanup = UnixPidCleanupGuard {
        pid_file: desc_pid_file.clone(),
        tmp_file: desc_tmp_file.clone(),
    };
    let script = unix_handshake_script(&desc_pid_file, &desc_tmp_file, "exit 0");
    let started_at = Instant::now();

    let (outcome, metrics) = with_reader_metrics(|| {
        run_os_process_with_budgets(
            "/bin/sh",
            &["-c", &script],
            Duration::from_secs(2),
            Duration::from_millis(60),
            Duration::from_millis(120),
        )
    });
    let elapsed = started_at.elapsed();
    let descendant_alive = unix_pid_alive(&desc_pid_file);
    let error = outcome.expect_err("normal exit with inherited stdout and stderr must time out");

    assert!(elapsed < Duration::from_millis(750), "elapsed={elapsed:?}");
    assert!(descendant_alive);
    assert_eq!(metrics.started, 2);
    assert_eq!(metrics.active, 0);
    assert_eq!(metrics.stdout_exit, Some(PipeExit::Cancelled));
    assert_eq!(metrics.stderr_exit, Some(PipeExit::Cancelled));
    assert!(
        matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ref detail,
                ..
            } if detail.contains("remained open after process exit")
        ),
        "unexpected error: {error:?}"
    );
}

#[cfg(windows)]
struct WindowsPidCleanupGuard {
    pid_file: std::path::PathBuf,
    tag: String,
}

#[cfg(windows)]
impl Drop for WindowsPidCleanupGuard {
    fn drop(&mut self) {
        if let Ok(raw) = std::fs::read_to_string(&self.pid_file) {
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
        let sweep = format!(
            "Get-CimInstance Win32_Process | Where-Object {{ $_.ProcessId -ne $PID -and $_.CommandLine -like '*{}*' }} | ForEach-Object {{ Stop-Process -Id $_.ProcessId -Force -ErrorAction SilentlyContinue }}",
            self.tag
        );
        let _ = Command::new("powershell")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                &sweep,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

#[cfg(windows)]
fn windows_pid_alive(pid_file: &Path) -> bool {
    let raw = std::fs::read_to_string(pid_file).expect("descendant pid file must exist");
    let pid: u32 = raw.trim().parse().expect("valid numeric windows pid");
    let probe = format!(
        "if (Get-Process -Id {pid} -ErrorAction SilentlyContinue) {{ exit 0 }} else {{ exit 1 }}"
    );
    Command::new("powershell")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            &probe,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("probe windows pid")
        .success()
}

#[cfg(windows)]
fn ps_single_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

#[cfg(windows)]
fn windows_handshake_script(
    dir: &Path,
    pid_file: &Path,
    tmp_file: &Path,
    tag: &str,
    parent_action: &str,
) -> String {
    let desc_script = dir.join(format!("{tag}.ps1"));
    let tmp_quoted = ps_single_quote(&tmp_file.display().to_string());
    let pid_quoted = ps_single_quote(&pid_file.display().to_string());
    let child_body = format!(
        "Set-Content -Path {tmp_quoted} -Value $PID\nMove-Item -Force {tmp_quoted} {pid_quoted}\nStart-Sleep -Seconds 15\n",
    );
    std::fs::write(&desc_script, child_body).expect("write descendant script");
    let script_arg = ps_single_quote(&format!("\"{}\"", desc_script.display()));
    format!(
        "$p = Start-Process -FilePath powershell -ArgumentList '-NoLogo','-NoProfile','-NonInteractive','-ExecutionPolicy','Bypass','-File',{script_arg} -NoNewWindow -PassThru; \
         while (-not (Test-Path {pid_quoted})) {{ Start-Sleep -Milliseconds 10 }}; \
         if ([int](Get-Content -Path {pid_quoted} -Raw).Trim() -ne $p.Id) {{ throw 'published pid mismatch' }}; \
         [Console]::Out.WriteLine('READY'); [Console]::Out.Flush(); \
         {parent_action}",
    )
}

#[cfg(windows)]
#[test]
fn windows_inherited_pipe_descendant_cancels_both_readers_on_timeout() {
    let dir = tempfile::tempdir().expect("tempdir");
    let work_dir = dir.path().join("has space");
    std::fs::create_dir_all(&work_dir).expect("create spaced temp subdir");
    let desc_pid_file = work_dir.join("desc.pid");
    let desc_tmp_file = work_dir.join("desc.pid.tmp");
    let tag = format!(
        "fracture-exec-timeout-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    );
    let _cleanup = WindowsPidCleanupGuard {
        pid_file: desc_pid_file.clone(),
        tag: tag.clone(),
    };
    let ps = windows_handshake_script(
        &work_dir,
        &desc_pid_file,
        &desc_tmp_file,
        &tag,
        "Start-Sleep -Seconds 20",
    );
    let started_at = Instant::now();

    let (outcome, metrics) = with_reader_metrics(|| {
        run_os_process_with_budgets(
            "powershell",
            &["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &ps],
            Duration::from_secs(2),
            Duration::from_millis(120),
            Duration::from_millis(120),
        )
    });
    let elapsed = started_at.elapsed();
    let descendant_alive = windows_pid_alive(&desc_pid_file);
    let error = outcome.expect_err("windows timed-out process with descendant must fail");

    assert!(elapsed < Duration::from_secs(4), "elapsed={elapsed:?}");
    assert!(descendant_alive);
    assert_eq!(metrics.started, 2);
    assert_eq!(metrics.active, 0);
    assert_eq!(metrics.stdout_exit, Some(PipeExit::Cancelled));
    assert_eq!(metrics.stderr_exit, Some(PipeExit::Cancelled));
    assert!(
        matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ref detail,
                ref stdout,
                ..
            } if detail.contains("timed out after") && stdout.contains("READY")
        ),
        "unexpected error: {error:?}"
    );
}

#[cfg(windows)]
#[test]
fn windows_normal_exit_with_both_pipes_inherited_cancels_both_readers() {
    let dir = tempfile::tempdir().expect("tempdir");
    let work_dir = dir.path().join("has space");
    std::fs::create_dir_all(&work_dir).expect("create spaced temp subdir");
    let desc_pid_file = work_dir.join("desc.pid");
    let desc_tmp_file = work_dir.join("desc.pid.tmp");
    let tag = format!(
        "fracture-exec-drain-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos()
    );
    let _cleanup = WindowsPidCleanupGuard {
        pid_file: desc_pid_file.clone(),
        tag: tag.clone(),
    };
    let ps = windows_handshake_script(&work_dir, &desc_pid_file, &desc_tmp_file, &tag, "exit 0");
    let started_at = Instant::now();

    let (outcome, metrics) = with_reader_metrics(|| {
        run_os_process_with_budgets(
            "powershell",
            &["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &ps],
            Duration::from_secs(5),
            Duration::from_millis(120),
            Duration::from_millis(150),
        )
    });
    let elapsed = started_at.elapsed();
    let descendant_alive = windows_pid_alive(&desc_pid_file);
    let error =
        outcome.expect_err("windows normal exit with inherited pipes must time out cleanly");

    assert!(elapsed < Duration::from_secs(4), "elapsed={elapsed:?}");
    assert!(descendant_alive);
    assert_eq!(metrics.started, 2);
    assert_eq!(metrics.active, 0);
    assert_eq!(metrics.stdout_exit, Some(PipeExit::Cancelled));
    assert_eq!(metrics.stderr_exit, Some(PipeExit::Cancelled));
    assert!(
        matches!(
            error,
            OsProxyError::Command {
                kind: CommandFailureKind::Timeout,
                ref detail,
                ..
            } if detail.contains("remained open after process exit")
        ),
        "unexpected error: {error:?}"
    );
}

struct ScriptedChild {
    outcomes: std::collections::VecDeque<std::io::Result<bool>>,
    wait_outcome: Option<std::io::Result<()>>,
    observed_calls: Arc<AtomicUsize>,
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
    let calls = Arc::new(AtomicUsize::new(0));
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
    let calls = Arc::new(AtomicUsize::new(0));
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
    let calls = Arc::new(AtomicUsize::new(0));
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
    let calls = Arc::new(AtomicUsize::new(0));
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
    let script = "i=0; while [ $i -lt 4000 ]; do echo out-$i; echo err-$i >&2; i=$((i+1)); done";

    let stdout = run_os_process_with_timeout("/bin/sh", &["-c", script], Duration::from_secs(5))
        .expect("large dual-pipe output must not deadlock");

    assert!(stdout.contains("out-0\n"));
    assert!(stdout.contains("out-3999\n"));
}
