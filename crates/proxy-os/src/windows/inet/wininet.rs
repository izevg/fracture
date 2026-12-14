use crate::error::OsProxyError;
use crate::model::adapter::{ProxyEndpointStatus, ProxyLayerStatus};
use crate::model::snapshot::WinInetSnapshot;

const INTERNET_SETTINGS: &str = r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

pub trait WinInetStore: Send + Sync {
    fn read(&self) -> Result<WinInetSnapshot, OsProxyError>;
    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError>;
    fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError>;
    fn disable(&self) -> Result<(), OsProxyError>;
}

#[derive(Debug, Default, Clone, Copy)]
pub struct RealWinInetStore;

fn read_reg_value_or_default<T: Default>(
    result: std::io::Result<T>,
    value_name: &str,
) -> Result<T, OsProxyError> {
    match result {
        Ok(value) => Ok(value),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(OsProxyError::ReadFailed(format!(
            "failed to read {value_name} from Internet Settings: {error}"
        ))),
    }
}

#[cfg(target_os = "windows")]
impl WinInetStore for RealWinInetStore {
    fn read(&self) -> Result<WinInetSnapshot, OsProxyError> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let settings = hkcu.open_subkey(INTERNET_SETTINGS).map_err(|error| {
            OsProxyError::ReadFailed(format!("failed to open Internet Settings: {error}"))
        })?;

        let proxy_enable: u32 =
            read_reg_value_or_default(settings.get_value("ProxyEnable"), "ProxyEnable")?;
        let proxy_server: String =
            read_reg_value_or_default(settings.get_value("ProxyServer"), "ProxyServer")?;
        let proxy_override: String =
            read_reg_value_or_default(settings.get_value("ProxyOverride"), "ProxyOverride")?;

        Ok(WinInetSnapshot {
            proxy_enable,
            proxy_server,
            proxy_override,
            applied_endpoint: None,
            pending_endpoint: None,
        })
    }

    fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (settings, _) = hkcu.create_subkey(INTERNET_SETTINGS).map_err(|error| {
            OsProxyError::OperationFailed(format!(
                "failed to open Internet Settings for write: {error}"
            ))
        })?;

        settings
            .set_value("ProxyServer", &format!("{host}:{port}"))
            .map_err(|error| {
                OsProxyError::OperationFailed(format!("failed to set ProxyServer: {error}"))
            })?;
        settings.set_value("ProxyEnable", &1u32).map_err(|error| {
            OsProxyError::OperationFailed(format!("failed to set ProxyEnable: {error}"))
        })?;
        settings
            .set_value("ProxyOverride", &format_bypass(bypass))
            .map_err(|error| {
                OsProxyError::OperationFailed(format!("failed to set ProxyOverride: {error}"))
            })?;

        notify_wininet_changed();
        Ok(())
    }

    fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (settings, _) = hkcu.create_subkey(INTERNET_SETTINGS).map_err(|error| {
            OsProxyError::RestoreFailed(format!(
                "failed to open Internet Settings for restore: {error}"
            ))
        })?;

        settings
            .set_value("ProxyEnable", &snapshot.proxy_enable)
            .map_err(|error| {
                OsProxyError::RestoreFailed(format!("failed to restore ProxyEnable: {error}"))
            })?;
        settings
            .set_value("ProxyServer", &snapshot.proxy_server)
            .map_err(|error| {
                OsProxyError::RestoreFailed(format!("failed to restore ProxyServer: {error}"))
            })?;
        settings
            .set_value("ProxyOverride", &snapshot.proxy_override)
            .map_err(|error| {
                OsProxyError::RestoreFailed(format!("failed to restore ProxyOverride: {error}"))
            })?;

        notify_wininet_changed();
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (settings, _) = hkcu.create_subkey(INTERNET_SETTINGS).map_err(|error| {
            OsProxyError::OperationFailed(format!(
                "failed to open Internet Settings for disable: {error}"
            ))
        })?;

        settings.set_value("ProxyEnable", &0u32).map_err(|error| {
            OsProxyError::OperationFailed(format!("failed to disable ProxyEnable: {error}"))
        })?;

        notify_wininet_changed();
        Ok(())
    }
}

#[cfg(target_os = "windows")]
fn notify_wininet_changed() {
    use windows::Win32::Networking::WinInet::{
        InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
    };

    unsafe {
        let _ = InternetSetOptionW(None, INTERNET_OPTION_SETTINGS_CHANGED, None, 0);
        let _ = InternetSetOptionW(None, INTERNET_OPTION_REFRESH, None, 0);
    }
}

pub fn format_bypass(bypass: &[String]) -> String {
    let mut parts: Vec<String> = bypass.to_vec();
    if !parts
        .iter()
        .any(|entry| entry.eq_ignore_ascii_case("<local>"))
    {
        parts.insert(0, "<local>".to_string());
    }
    parts.join(";")
}

pub fn parse_bypass_list(proxy_override: &str) -> Vec<String> {
    if proxy_override.trim().is_empty() {
        return Vec::new();
    }

    proxy_override
        .split(';')
        .map(str::trim)
        .filter(|entry| !entry.is_empty())
        .map(ToString::to_string)
        .collect()
}

pub fn parse_host_port(server: &str) -> ProxyEndpointStatus {
    let server = server.trim();
    if server.is_empty() {
        return ProxyEndpointStatus::disabled();
    }

    let (host, port_str) = match server.rsplit_once(':') {
        Some(parts) => parts,
        None => return ProxyEndpointStatus::disabled(),
    };

    let port = match port_str.parse::<u16>() {
        Ok(port) => port,
        Err(_) => return ProxyEndpointStatus::disabled(),
    };

    ProxyEndpointStatus {
        enabled: true,
        host: Some(host.to_string()),
        port: Some(port),
    }
}

pub fn layer_status_from_snapshot(snapshot: &WinInetSnapshot) -> ProxyLayerStatus {
    let enabled = snapshot.proxy_enable != 0;
    let endpoint = if enabled {
        parse_host_port(&snapshot.proxy_server)
    } else {
        ProxyEndpointStatus::disabled()
    };

    ProxyLayerStatus {
        enabled,
        http: endpoint.clone(),
        https: endpoint.clone(),
        socks: endpoint,
    }
}

pub fn endpoint_snapshot_from_status(
    status: &ProxyEndpointStatus,
) -> crate::model::snapshot::ProxyEndpointSnapshot {
    crate::model::snapshot::ProxyEndpointSnapshot {
        enabled: status.enabled,
        host: status.host.clone(),
        port: status.port,
    }
}

#[cfg(test)]
mod tests {
    use crate::TEST_PORT;
    use std::sync::{Arc, Mutex};

    use super::*;

    struct MockWinInetStore {
        state: Mutex<WinInetSnapshot>,
        calls: Mutex<Vec<String>>,
    }

    impl MockWinInetStore {
        fn new(initial: WinInetSnapshot) -> Self {
            Self {
                state: Mutex::new(initial),
                calls: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl WinInetStore for MockWinInetStore {
        fn read(&self) -> Result<WinInetSnapshot, OsProxyError> {
            self.calls.lock().unwrap().push("read".into());
            Ok(self.state.lock().unwrap().clone())
        }

        fn enable(&self, host: &str, port: u16, bypass: &[String]) -> Result<(), OsProxyError> {
            self.calls.lock().unwrap().push("enable".into());
            let mut state = self.state.lock().unwrap();
            state.proxy_enable = 1;
            state.proxy_server = format!("{host}:{port}");
            state.proxy_override = format_bypass(bypass);
            Ok(())
        }

        fn restore(&self, snapshot: &WinInetSnapshot) -> Result<(), OsProxyError> {
            self.calls.lock().unwrap().push("restore".into());
            *self.state.lock().unwrap() = snapshot.clone();
            Ok(())
        }

        fn disable(&self) -> Result<(), OsProxyError> {
            self.calls.lock().unwrap().push("disable".into());
            self.state.lock().unwrap().proxy_enable = 0;
            Ok(())
        }
    }

    #[test]
    fn format_bypass_prepends_local_when_missing() {
        let bypass = format_bypass(&["localhost".to_string(), "127.0.0.1".to_string()]);
        assert_eq!(bypass, "<local>;localhost;127.0.0.1");
    }

    #[test]
    fn format_bypass_keeps_existing_local_entry() {
        let bypass = format_bypass(&["<local>".to_string(), "localhost".to_string()]);
        assert_eq!(bypass, "<local>;localhost");
    }

    #[test]
    fn parse_host_port_extracts_endpoint() {
        let endpoint = parse_host_port(&format!("127.0.0.1:{TEST_PORT}"));
        assert!(endpoint.enabled);
        assert_eq!(endpoint.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(endpoint.port, Some(TEST_PORT));
    }

    #[test]
    fn layer_status_uses_same_server_for_all_protocols() {
        let snapshot = WinInetSnapshot {
            proxy_enable: 1,
            proxy_server: format!("127.0.0.1:{TEST_PORT}"),
            proxy_override: "<local>;localhost".into(),
            applied_endpoint: None,
            pending_endpoint: None,
        };

        let layer = layer_status_from_snapshot(&snapshot);
        assert!(layer.enabled);
        assert_eq!(layer.http.port, Some(TEST_PORT));
        assert_eq!(layer.https.port, Some(TEST_PORT));
        assert_eq!(layer.socks.port, Some(TEST_PORT));
    }

    #[test]
    fn mock_store_enable_restore_sequence() {
        let store = Arc::new(MockWinInetStore::new(WinInetSnapshot {
            proxy_enable: 0,
            proxy_server: String::new(),
            proxy_override: String::new(),
            applied_endpoint: None,
            pending_endpoint: None,
        }));

        let original = store.read().unwrap();
        store
            .enable("127.0.0.1", TEST_PORT, &["localhost".to_string()])
            .unwrap();
        let enabled = store.read().unwrap();
        assert_eq!(enabled.proxy_enable, 1);
        assert_eq!(enabled.proxy_server, format!("127.0.0.1:{TEST_PORT}"));

        store.restore(&original).unwrap();
        let restored = store.read().unwrap();
        assert_eq!(restored.proxy_enable, 0);
        assert_eq!(
            store.calls(),
            vec![
                "read".to_string(),
                "enable".to_string(),
                "read".to_string(),
                "restore".to_string(),
                "read".to_string()
            ]
        );
    }

    #[test]
    fn reg_value_helper_defaults_only_missing_entries() {
        let missing = read_reg_value_or_default::<u32>(
            Err(std::io::Error::new(std::io::ErrorKind::NotFound, "missing")),
            "ProxyEnable",
        );

        assert_eq!(missing.expect("missing value defaults to 0"), 0);
    }

    #[test]
    fn reg_value_helper_propagates_non_missing_registry_errors_as_read_failed() {
        let err = read_reg_value_or_default::<u32>(
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "access denied",
            )),
            "ProxyEnable",
        )
        .expect_err("permission denied must not default to disabled");

        assert!(matches!(err, OsProxyError::ReadFailed(_)));
    }
}
