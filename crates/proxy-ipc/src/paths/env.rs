//! Canonical `Fracture` environment variable names with legacy `ACCESS_PROXY_*` fallbacks.

pub const FRACTURE_IPC: &str = "FRACTURE_IPC";
pub const LEGACY_IPC: &str = "ACCESS_PROXY_IPC";

pub const FRACTURE_CONFIG: &str = "FRACTURE_CONFIG";
pub const LEGACY_CONFIG: &str = "ACCESS_PROXY_CONFIG";

pub const FRACTURE_STATE_DIR: &str = "FRACTURE_STATE_DIR";
pub const LEGACY_STATE_DIR: &str = "ACCESS_PROXY_STATE_DIR";

/// Linux tunnel DNS backend selector: `auto` | `resolvectl` | `resolv-conf`.
/// Read once by fracture-service at startup; no legacy alias.
pub const FRACTURE_TUNNEL_DNS_BACKEND: &str = "FRACTURE_TUNNEL_DNS_BACKEND";

pub const FRACTURE_XRAY: &str = "FRACTURE_XRAY";
pub const LEGACY_XRAY: &str = "ACCESS_PROXY_XRAY";

pub const FRACTURE_SOCKET_GROUP: &str = "FRACTURE_SOCKET_GROUP";
pub const LEGACY_SOCKET_GROUP: &str = "ACCESS_PROXY_SOCKET_GROUP";

/// Reads `primary`, then `legacy` if unset.
pub fn read_env(primary: &str, legacy: &str) -> Option<String> {
    std::env::var(primary)
        .or_else(|_| std::env::var(legacy))
        .ok()
}
