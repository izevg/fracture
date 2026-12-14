use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::mpsc;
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
    let stdout_rx = child.stdout.take().map(spawn_pipe_reader);
    let stderr_rx = child.stderr.take().map(spawn_pipe_reader);

    let status = match wait_for_exit(&mut child, timeout) {
        WaitOutcome::Exited(status) => status,
        WaitOutcome::TimedOut => {
            terminate_and_reap(&mut child);
            let stdout = recv_pipe_best_effort(stdout_rx, PIPE_DRAIN_AFTER_TIMEOUT);
            let stderr = recv_pipe_best_effort(stderr_rx, PIPE_DRAIN_AFTER_TIMEOUT);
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
            terminate_and_reap(&mut child);
            let _ = recv_pipe_best_effort(stdout_rx, PIPE_DRAIN_AFTER_TIMEOUT);
            let _ = recv_pipe_best_effort(stderr_rx, PIPE_DRAIN_AFTER_TIMEOUT);
            return Err(OsProxyError::command(
                program,
                CommandFailureKind::Spawn,
                format!("failed while waiting for {program}: {error}"),
                String::new(),
            ));
        }
    };

    let stdout = recv_pipe_checked(stdout_rx, PIPE_DRAIN_AFTER_EXIT, program, "stdout")?;
    let stderr = recv_pipe_checked(stderr_rx, PIPE_DRAIN_AFTER_EXIT, program, "stderr")?;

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

fn terminate_and_reap(child: &mut Child) {
    let _ = child.kill();
    let deadline = Instant::now() + KILL_REAP_BUDGET;
    loop {
        match child.try_wait() {
            Ok(Some(_)) | Err(_) => return,
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    return;
                }
                std::thread::sleep(POLL_INTERVAL.min(deadline - now));
            }
        }
    }
}

fn spawn_pipe_reader<R: Read + Send + 'static>(
    mut reader: R,
) -> mpsc::Receiver<std::io::Result<String>> {
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut buf = Vec::new();
        let outcome = reader
            .read_to_end(&mut buf)
            .map(|_| String::from_utf8_lossy(&buf).into_owned());
        let _ = tx.send(outcome);
    });
    rx
}

fn recv_pipe_best_effort(
    rx: Option<mpsc::Receiver<std::io::Result<String>>>,
    budget: Duration,
) -> String {
    rx.and_then(|channel| channel.recv_timeout(budget).ok())
        .and_then(Result::ok)
        .unwrap_or_default()
}

fn recv_pipe_checked(
    rx: Option<mpsc::Receiver<std::io::Result<String>>>,
    budget: Duration,
    program: &str,
    stream: &str,
) -> Result<String, OsProxyError> {
    let Some(channel) = rx else {
        return Ok(String::new());
    };
    match channel.recv_timeout(budget) {
        Ok(Ok(text)) => Ok(text),
        Ok(Err(error)) => Err(OsProxyError::command(
            program,
            CommandFailureKind::Spawn,
            format!("failed to read {stream} from {program}: {error}"),
            String::new(),
        )),
        Err(mpsc::RecvTimeoutError::Timeout) => Err(OsProxyError::command(
            program,
            CommandFailureKind::Timeout,
            format!("{program} {stream} remained open after process exit"),
            String::new(),
        )),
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
            run_os_process_with_timeout("/bin/sh", &["-c", &script], Duration::from_millis(120))
                .expect_err("hung process must time out");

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
        if let Ok(raw_pid) = std::fs::read_to_string(&pid_file) {
            let pid = raw_pid.trim();
            if !pid.is_empty() {
                let probe = Command::new("/bin/kill")
                    .args(["-0", pid])
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .expect("probe timed-out child pid");
                assert!(
                    !probe.success(),
                    "timed-out child process {pid} must be terminated"
                );
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn inherited_pipe_descendant_does_not_hang_after_timeout() {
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
