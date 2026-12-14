use std::process::{Command, Output};

use crate::error::{CommandFailureKind, OsProxyError};
use crate::model::snapshot::MacOsProxySettings;

use super::net::preferences;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CommandOutput {
    pub stdout: String,
    pub stderr: String,
}

impl CommandOutput {
    pub fn combined(&self) -> String {
        match (self.stdout.trim().is_empty(), self.stderr.trim().is_empty()) {
            (true, true) => String::new(),
            (false, true) => self.stdout.clone(),
            (true, false) => self.stderr.clone(),
            (false, false) => format!("{}\n{}", self.stdout, self.stderr),
        }
    }

    fn from_process(program: &str, args: &[&str], raw: Output) -> Result<Self, OsProxyError> {
        let captured = Self {
            stdout: String::from_utf8_lossy(&raw.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&raw.stderr).into_owned(),
        };
        if raw.status.success() {
            return Ok(captured);
        }
        let exit_code = raw.status.code().unwrap_or(-1);
        let summary = format!(
            "{program} {} exited with {exit_code}: {}",
            args.join(" "),
            captured.stderr.trim()
        );
        Err(OsProxyError::command(
            program,
            CommandFailureKind::Exited(exit_code),
            summary,
            captured.stderr,
        )
        .with_stdout(captured.stdout))
    }
}

pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError>;

    /// Runs a command and preserves both stdout and stderr on exit 0.
    /// Defaults to `run()` with empty stderr for existing callers/doubles.
    fn run_with_stderr(&self, program: &str, args: &[&str]) -> Result<CommandOutput, OsProxyError> {
        self.run(program, args).map(|stdout| CommandOutput {
            stdout,
            stderr: String::new(),
        })
    }

    fn capture_proxy_settings(
        &self,
        _service: &str,
    ) -> Result<Option<MacOsProxySettings>, OsProxyError> {
        Ok(None)
    }

    fn restore_proxy_settings(&self, _settings: &MacOsProxySettings) -> Result<(), OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RealCommandRunner;

impl CommandRunner for RealCommandRunner {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError> {
        crate::exec::run_os_process(program, args)
    }

    fn run_with_stderr(&self, program: &str, args: &[&str]) -> Result<CommandOutput, OsProxyError> {
        let raw = Command::new(program)
            .args(args)
            .output()
            .map_err(|io_err| {
                OsProxyError::command(
                    program,
                    CommandFailureKind::Spawn,
                    format!("failed to spawn {program}: {io_err}"),
                    String::new(),
                )
            })?;
        CommandOutput::from_process(program, args, raw)
    }

    fn capture_proxy_settings(
        &self,
        service: &str,
    ) -> Result<Option<MacOsProxySettings>, OsProxyError> {
        preferences::capture(service).map(Some)
    }

    fn restore_proxy_settings(&self, settings: &MacOsProxySettings) -> Result<(), OsProxyError> {
        preferences::restore(settings)
    }
}
