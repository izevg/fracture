//! Which connection modes this build can start. One owner for the answer: the actor
//! rejects unsupported modes up front and `StatusSnapshot.supported_modes` publishes it.
//! `cfg(target_os)` selects whole constants, never code inside a function body.

use proxy_core::{ConnectionMode, IpcErrorKind, ProxyError};

/// macOS: `networksetup` system proxy and the xray native tun in the root service
/// (no Network Extension, operator rule).
#[cfg(target_os = "macos")]
const SUPPORTED: &[ConnectionMode] = &[ConnectionMode::Proxy, ConnectionMode::Tunnel];
/// Windows: WinINET/WinHTTP system proxy and the xray native tun.
#[cfg(target_os = "windows")]
const SUPPORTED: &[ConnectionMode] = &[ConnectionMode::Proxy, ConnectionMode::Tunnel];
/// Linux has both strategies. The daemon checks the caller's desktop session before allowing Proxy.
#[cfg(target_os = "linux")]
const SUPPORTED: &[ConnectionMode] = &[ConnectionMode::Proxy, ConnectionMode::Tunnel];
#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
const SUPPORTED: &[ConnectionMode] = &[ConnectionMode::Tunnel];

/// Modes the running platform can start.
#[must_use]
pub fn supported_modes() -> Vec<ConnectionMode> {
    SUPPORTED.to_vec()
}

/// Typed refusal for a mode outside `supported` (`Connect` fails closed).
pub(super) fn ensure_in(
    supported: &[ConnectionMode],
    mode: ConnectionMode,
) -> Result<(), ProxyError> {
    if supported.contains(&mode) {
        return Ok(());
    }
    Err(ProxyError::new(
        IpcErrorKind::Unsupported,
        "connect.mode_unsupported_on_platform",
        "The selected connection mode is not supported on this platform",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_supported_modes_match_platform() {
        let modes = supported_modes();
        #[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux"))]
        assert_eq!(modes, vec![ConnectionMode::Proxy, ConnectionMode::Tunnel]);
        #[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
        assert_eq!(modes, vec![ConnectionMode::Tunnel]);
        assert!(!modes.is_empty());
    }

    #[test]
    fn unsupported_mode_is_typed() {
        let error = ensure_in(&[ConnectionMode::Proxy], ConnectionMode::Tunnel).unwrap_err();
        assert_eq!(error.kind, IpcErrorKind::Unsupported);
        assert_eq!(error.code, "connect.mode_unsupported_on_platform");
        assert!(ensure_in(&[ConnectionMode::Proxy], ConnectionMode::Proxy).is_ok());
    }
}
