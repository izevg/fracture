//! Subscription source and update metadata.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

use crate::profile::features::SubscriptionCapabilities;

/// Where the active subscription profile set comes from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum SubscriptionSource {
    /// Remote subscription URL (VLESS / base64 list).
    Url { url: String },
    /// Local file path containing subscription content.
    ///
    /// Rejected over IPC: the tray reads the file as the user and sends [`Self::Inline`].
    LocalFile { path: String },
    /// Subscription body already read by the unprivileged tray.
    Inline { body: String },
}

/// Metadata about the last subscription install or update attempt.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SubscriptionMetadata {
    /// Timestamp of the last successful update, if any.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_update: Option<DateTime<Utc>>,
    /// Number of profiles parsed from the last successful update.
    #[serde(default)]
    pub profile_count: u32,
    /// Last error message from install/update, if the attempt failed.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    /// Profile capability snapshot from the last successful update.
    #[serde(default)]
    pub capabilities: SubscriptionCapabilities,
    /// User-facing notice when profile selection was adjusted after update.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_selection_notice: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subscription_metadata_defaults_capabilities_from_empty_json() {
        let metadata: SubscriptionMetadata = serde_json::from_str("{}").unwrap();
        assert_eq!(metadata.capabilities, SubscriptionCapabilities::default());
        assert!(metadata.capabilities.profiles.is_empty());
        assert_eq!(metadata.capabilities.supported_profile_count, 0);
    }
}
