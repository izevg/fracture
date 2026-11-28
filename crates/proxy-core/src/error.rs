//! Typed errors suitable for IPC responses and UI display.

use serde::{Deserialize, Serialize};

use crate::profile::features::SubscriptionCapabilities;

/// Stable IPC error class. UI matches on this, never on message text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum IpcErrorKind {
    Unauthorized,
    InvalidInput,
    NotFound,
    Unsupported,
    ServiceBusy,
    OsAdapter,
    Engine,
    Subscription,
    Io,
    /// Every connection-carousel candidate failed its probe (canon.connect-carousel C7).
    ConnectProbeExhausted,
    /// The connection-carousel probe could not run at all (canon.connect-carousel C7).
    ConnectProbeUnavailable,
    /// The engine is up but a proxy-probe through its inbound failed: no proven
    /// egress, so the session is never reported Connected (canon.tunnel-proxy-dead D5).
    EgressUnreachable,
    /// The only xray config available is a stale on-disk file written by an older
    /// builder and no subscription links could be obtained to regenerate it.
    StaleXrayConfig,
    #[default]
    Internal,
}

impl IpcErrorKind {
    /// Stable machine-readable code for this kind.
    pub fn as_code(self) -> &'static str {
        match self {
            Self::Unauthorized => "ipc.unauthorized",
            Self::InvalidInput => "ipc.invalid_input",
            Self::NotFound => "ipc.not_found",
            Self::Unsupported => "ipc.unsupported",
            Self::ServiceBusy => "ipc.service_busy",
            Self::OsAdapter => "ipc.os_adapter",
            Self::Engine => "ipc.engine",
            Self::Subscription => "ipc.subscription",
            Self::Io => "ipc.io",
            Self::ConnectProbeExhausted => "ipc.connect_probe_exhausted",
            Self::ConnectProbeUnavailable => "ipc.connect_probe_unavailable",
            Self::EgressUnreachable => "ipc.egress_unreachable",
            Self::StaleXrayConfig => "ipc.stale_xray_config",
            Self::Internal => "ipc.internal",
        }
    }
}

/// Structured error returned over IPC and shown in the UI.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct ProxyError {
    /// Typed error class for UI matching (defaults to `internal` for legacy frames).
    #[serde(default)]
    pub kind: IpcErrorKind,
    /// Stable machine-readable error code (e.g. `validation.domain_invalid`).
    pub code: String,
    /// Human-readable message safe to display in the tray UI.
    pub user_message: String,
    /// Optional technical context for logs and support.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub debug_context: Option<String>,
    /// Structured subscription capabilities when build fails before runtime config exists.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Box<SubscriptionCapabilities>>,
}

impl Default for ProxyError {
    fn default() -> Self {
        Self {
            kind: IpcErrorKind::Internal,
            code: String::new(),
            user_message: String::new(),
            debug_context: None,
            capabilities: None,
        }
    }
}

impl std::fmt::Display for ProxyError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.user_message)
    }
}

impl ProxyError {
    /// Creates an error with an explicit [`IpcErrorKind`] chosen at the construction site.
    pub fn new(
        kind: IpcErrorKind,
        code: impl Into<String>,
        user_message: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            code: code.into(),
            user_message: user_message.into(),
            debug_context: None,
            capabilities: None,
        }
    }

    /// Alias for [`ProxyError::new`].
    pub fn with_kind(
        kind: IpcErrorKind,
        code: impl Into<String>,
        user_message: impl Into<String>,
    ) -> Self {
        Self::new(kind, code, user_message)
    }

    /// Creates an error with an additional debug context string.
    pub fn with_debug(
        kind: IpcErrorKind,
        code: impl Into<String>,
        user_message: impl Into<String>,
        debug_context: impl Into<String>,
    ) -> Self {
        Self {
            kind,
            code: code.into(),
            user_message: user_message.into(),
            debug_context: Some(debug_context.into()),
            capabilities: None,
        }
    }

    /// Attaches structured subscription capabilities for preview/diagnostics paths.
    pub fn with_capabilities(mut self, capabilities: SubscriptionCapabilities) -> Self {
        self.capabilities = Some(Box::new(capabilities));
        self
    }
}

/// Internal validation failures mapped to [`ProxyError`].
#[derive(Debug, thiserror::Error)]
pub enum ValidationError {
    #[error("{0}")]
    Invalid(Box<ProxyError>),
}

impl From<ProxyError> for ValidationError {
    fn from(error: ProxyError) -> Self {
        Self::Invalid(Box::new(error))
    }
}

impl ValidationError {
    /// Returns the underlying [`ProxyError`].
    pub fn into_proxy_error(self) -> ProxyError {
        match self {
            Self::Invalid(error) => *error,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ipc_error_kind_roundtrip() {
        for kind in [
            IpcErrorKind::Unauthorized,
            IpcErrorKind::InvalidInput,
            IpcErrorKind::NotFound,
            IpcErrorKind::Unsupported,
            IpcErrorKind::ServiceBusy,
            IpcErrorKind::OsAdapter,
            IpcErrorKind::Engine,
            IpcErrorKind::ConnectProbeExhausted,
            IpcErrorKind::ConnectProbeUnavailable,
            IpcErrorKind::EgressUnreachable,
            IpcErrorKind::StaleXrayConfig,
            IpcErrorKind::Subscription,
            IpcErrorKind::Io,
            IpcErrorKind::Internal,
        ] {
            let json = serde_json::to_string(&kind).expect("serialize kind");
            let decoded: IpcErrorKind = serde_json::from_str(&json).expect("deserialize kind");
            assert_eq!(decoded, kind);
        }
        assert_eq!(
            serde_json::from_str::<IpcErrorKind>("\"unsupported\"").unwrap(),
            IpcErrorKind::Unsupported
        );
    }

    #[test]
    fn connect_probe_codes_are_stable() {
        assert_eq!(
            IpcErrorKind::ConnectProbeExhausted.as_code(),
            "ipc.connect_probe_exhausted"
        );
        assert_eq!(
            IpcErrorKind::ConnectProbeUnavailable.as_code(),
            "ipc.connect_probe_unavailable"
        );
    }

    #[test]
    fn egress_unreachable_wire_form_is_stable() {
        assert_eq!(
            serde_json::to_string(&IpcErrorKind::EgressUnreachable).unwrap(),
            "\"egress_unreachable\""
        );
        assert_eq!(
            IpcErrorKind::EgressUnreachable.as_code(),
            "ipc.egress_unreachable"
        );
    }

    #[test]
    fn stale_xray_config_wire_form_is_stable() {
        assert_eq!(
            serde_json::to_string(&IpcErrorKind::StaleXrayConfig).unwrap(),
            "\"stale_xray_config\""
        );
        assert_eq!(
            IpcErrorKind::StaleXrayConfig.as_code(),
            "ipc.stale_xray_config"
        );
    }

    #[test]
    fn proxy_error_kind_defaults_to_internal() {
        let error: ProxyError =
            serde_json::from_str(r#"{"code":"legacy","user_message":"old frame"}"#).unwrap();
        assert_eq!(error.kind, IpcErrorKind::Internal);
        assert_eq!(error.user_message, "old frame");
    }
}
