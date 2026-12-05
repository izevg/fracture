use serde::{Deserialize, Serialize};

/// The available stable release for the current installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum DesktopUpdate {
    Unavailable,
    UpToDate,
    Available {
        version: String,
        notes: String,
        can_install: bool,
        #[serde(default)]
        staged: bool,
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional, type = "number | null"))]
        download_size_bytes: Option<u64>,
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional = nullable))]
        build_number: Option<String>,
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional = nullable))]
        xray_version: Option<String>,
        #[serde(default)]
        #[cfg_attr(feature = "ts", ts(optional = nullable))]
        installer_source: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct UpdateProgressEvent {
    pub phase: String,
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    pub percent: Option<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum DesktopUpdateError {
    Busy,
    Preferences,
    Network,
    InvalidRelease,
    InvalidSignature,
    InvalidAsset,
    ReleaseChanged,
    DisconnectFirst,
    DisconnectFailed,
    PermissionRequired,
    ServiceUpdateRequired,
    InstallFailed,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn older_update_offer_defaults_optional_metadata() {
        let available: DesktopUpdate = serde_json::from_str(
            r#"{"status":"available","version":"1.2.3","notes":"","can_install":true}"#,
        )
        .unwrap();
        assert_eq!(
            available,
            DesktopUpdate::Available {
                version: "1.2.3".to_owned(),
                notes: String::new(),
                can_install: true,
                staged: false,
                download_size_bytes: None,
                build_number: None,
                xray_version: None,
                installer_source: None,
            },
        );
    }
}
