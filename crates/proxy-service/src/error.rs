//! Single mapping point from internal service errors to wire [`ProxyError`]s.

use proxy_core::{IpcErrorKind, ProxyError};
use proxy_os::OsProxyError;

use crate::config::store::ConfigStoreError;
use crate::config::writer::ConfigWriterError;
use crate::runtime::engine::EngineError;

pub fn store_error(error: ConfigStoreError) -> ProxyError {
    ProxyError::with_debug(
        IpcErrorKind::Internal,
        "config.save_failed",
        "Failed to save configuration",
        error.to_string(),
    )
}

pub fn os_proxy_error(error: OsProxyError) -> ProxyError {
    ProxyError::with_debug(
        IpcErrorKind::OsAdapter,
        "proxy.os_failed",
        "Failed to update system proxy settings",
        error.to_string(),
    )
}

pub fn tunnel_os_error(error: OsProxyError) -> ProxyError {
    ProxyError::with_debug(
        IpcErrorKind::OsAdapter,
        "tunnel.os_failed",
        "Failed to update system routes or DNS for the tunnel",
        error.to_string(),
    )
}

pub fn config_writer_error(error: ConfigWriterError) -> ProxyError {
    match error {
        ConfigWriterError::ValidationFailed { stderr } => ProxyError::with_debug(
            IpcErrorKind::InvalidInput,
            "xray.validation_failed",
            "Xray configuration validation failed",
            stderr,
        ),
        other => ProxyError::with_debug(
            IpcErrorKind::Internal,
            "xray.apply_failed",
            "Failed to apply Xray configuration",
            other.to_string(),
        ),
    }
}

pub fn engine_error(error: EngineError) -> ProxyError {
    match error {
        EngineError::XrayNotFound { message } => {
            ProxyError::new(IpcErrorKind::NotFound, "engine.xray_not_found", message)
        }
        EngineError::ValidationFailed { stderr } => ProxyError::with_debug(
            IpcErrorKind::InvalidInput,
            "xray.validation_failed",
            "Xray configuration validation failed",
            stderr,
        ),
        other => ProxyError::with_debug(
            IpcErrorKind::Internal,
            "engine.failed",
            "Xray engine operation failed",
            other.to_string(),
        ),
    }
}
