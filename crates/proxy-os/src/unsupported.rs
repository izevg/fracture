use crate::error::OsProxyError;
use crate::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use crate::model::snapshot::ProxySnapshot;

#[derive(Debug, Clone)]
pub(crate) struct UnsupportedProxyAdapter {
    #[allow(dead_code)]
    managed_services: Vec<String>,
    #[allow(dead_code)]
    manage_winhttp: bool,
}

impl UnsupportedProxyAdapter {
    pub(crate) fn new(managed_services: Vec<String>, manage_winhttp: bool) -> Self {
        Self {
            managed_services,
            manage_winhttp,
        }
    }
}

impl SystemProxyAdapter for UnsupportedProxyAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn restore(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        Err(OsProxyError::UnsupportedPlatform)
    }

    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        Ok(())
    }
}
