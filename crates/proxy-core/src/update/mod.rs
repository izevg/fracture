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
    },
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
