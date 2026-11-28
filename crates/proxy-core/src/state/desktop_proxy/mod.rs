//! Linux user-session handshake and typed settings operations on the Fracture socket.

use std::num::NonZeroU16;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "protocol", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopProxyAttach {
    DesktopProxySession { version: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "registration", rename_all = "snake_case")]
pub enum DesktopProxyRegistration {
    Accepted,
    Rejected,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "operation", rename_all = "snake_case", deny_unknown_fields)]
pub enum DesktopProxyCommand {
    Apply {
        port: NonZeroU16,
        bypass: Vec<String>,
    },
    Restore,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "result", rename_all = "snake_case")]
pub enum DesktopProxyResult {
    Applied,
    Restored,
    Failed,
}
