use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxyEndpointSnapshot {
    pub enabled: bool,
    pub host: Option<String>,
    pub port: Option<u16>,
}

impl ProxyEndpointSnapshot {
    pub fn disabled() -> Self {
        Self {
            enabled: false,
            host: None,
            port: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedServiceSnapshot {
    pub name: String,
    pub http: ProxyEndpointSnapshot,
    pub https: ProxyEndpointSnapshot,
    pub socks: ProxyEndpointSnapshot,
    pub bypass: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub macos: Option<MacOsProxySettings>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MacOsProxySettings {
    pub service_id: String,
    /// Binary property list containing only the keys managed by Fracture.
    pub properties: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinInetSnapshot {
    pub proxy_enable: u32,
    pub proxy_server: String,
    pub proxy_override: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WinHttpSnapshot {
    /// `None` means direct access / no proxy server.
    pub proxy: Option<String>,
    pub bypass: String,
}

/// Captured system proxy state for HTTP, HTTPS, and SOCKS before enable/restore.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProxySnapshot {
    pub http: ProxyEndpointSnapshot,
    pub https: ProxyEndpointSnapshot,
    pub socks: ProxyEndpointSnapshot,
    pub bypass: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub managed_services: Option<Vec<ManagedServiceSnapshot>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wininet: Option<WinInetSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub winhttp: Option<WinHttpSnapshot>,
}

impl ProxySnapshot {
    pub fn empty() -> Self {
        Self {
            http: ProxyEndpointSnapshot::disabled(),
            https: ProxyEndpointSnapshot::disabled(),
            socks: ProxyEndpointSnapshot::disabled(),
            bypass: Vec::new(),
            managed_services: None,
            wininet: None,
            winhttp: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::TEST_PORT;

    #[test]
    fn proxy_snapshot_roundtrip_json() {
        let snapshot = ProxySnapshot {
            http: ProxyEndpointSnapshot {
                enabled: true,
                host: Some("127.0.0.1".to_string()),
                port: Some(TEST_PORT),
            },
            https: ProxyEndpointSnapshot::disabled(),
            socks: ProxyEndpointSnapshot::disabled(),
            bypass: vec!["localhost".to_string()],
            managed_services: Some(vec![ManagedServiceSnapshot {
                name: "Wi-Fi".to_string(),
                http: ProxyEndpointSnapshot::disabled(),
                https: ProxyEndpointSnapshot::disabled(),
                socks: ProxyEndpointSnapshot::disabled(),
                bypass: vec![],
                macos: None,
            }]),
            wininet: Some(WinInetSnapshot {
                proxy_enable: 1,
                proxy_server: format!("127.0.0.1:{TEST_PORT}"),
                proxy_override: "<local>".to_string(),
            }),
            winhttp: Some(WinHttpSnapshot {
                proxy: Some(format!("127.0.0.1:{TEST_PORT}")),
                bypass: "localhost".to_string(),
            }),
        };

        let json = serde_json::to_string(&snapshot).expect("serialize");
        let decoded: ProxySnapshot = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(decoded, snapshot);
    }
}
