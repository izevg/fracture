use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::error::{CommandFailureKind, OsProxyError};

mod pipe;
#[cfg(test)]
mod tests;

use pipe::{drain_pipe_best_effort, drain_pipe_checked, spawn_pipe_reader, PipeStream};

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
    let stdout_reader = child
        .stdout
        .take()
        .map(|reader| spawn_pipe_reader(PipeStream::Stdout, reader));
    let stderr_reader = child
        .stderr
        .take()
        .map(|reader| spawn_pipe_reader(PipeStream::Stderr, reader));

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
