//! Subscription install/update progress DTOs for IPC streaming.

use serde::{Deserialize, Serialize};

/// Phase of a subscription install or update operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum SubscriptionProgressPhase {
    Downloading,
    Generating,
    Validating,
    Applying,
    Done,
    Error,
}

/// Structured progress update returned during subscription operations.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct SubscriptionProgress {
    pub phase: SubscriptionProgressPhase,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
