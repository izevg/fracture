//! High-level lifecycle state of the Fracture service.

use serde::{Deserialize, Serialize};

/// Overall service lifecycle state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum ServiceState {
    /// Service process is not running.
    Stopped,
    /// Service is running and ready to accept commands.
    Running,
    /// Service encountered a fatal or persistent error.
    Error,
}
