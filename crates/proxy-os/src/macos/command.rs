use crate::error::OsProxyError;
use crate::model::snapshot::MacOsProxySettings;

use super::net::preferences;

pub trait CommandRunner: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, OsProxyError>;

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
