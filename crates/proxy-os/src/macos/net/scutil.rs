use crate::error::OsProxyError;

use super::super::command::CommandRunner;

const SCUTIL: &str = "/usr/sbin/scutil";

/// Returns raw `scutil --proxy` output for debugging or aggregate inspection.
pub fn get_system_proxy_summary(runner: &dyn CommandRunner) -> Result<String, OsProxyError> {
    runner.run(SCUTIL, &["--proxy"])
}
