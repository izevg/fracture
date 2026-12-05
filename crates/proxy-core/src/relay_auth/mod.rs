//! Secret-free relay authorization and channel test contracts shared across IPC and UI.

use serde::{Deserialize, Serialize};

/// Public relay authorization status (never carries the raw access token).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VkAuthStatus {
    pub connected: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_at: Option<i64>,
}

/// Result of a live ICE signaling credential issuance test (never carries secrets).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct VkTurnTestResult {
    pub server_count: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub primary_address: Option<String>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub ttl_secs: i64,
}
