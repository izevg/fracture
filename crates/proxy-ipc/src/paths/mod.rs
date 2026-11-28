//! Platform-specific IPC endpoint paths, product directories and env overrides.

pub mod env;
pub mod product;

use self::env::{read_env, FRACTURE_IPC, LEGACY_IPC};

/// Linux IPC socket: created by systemd `RuntimeDirectory=fracture` (see `apps/fracture-multiplatform/bundle/linux/fracture.service`).
pub use proxy_core::consts::service::LINUX_SOCKET_PATH;
/// Group that owns the Linux socket (mode 0660); set via `FRACTURE_SOCKET_GROUP` in the unit.
pub const LINUX_SOCKET_GROUP: &str = "fracture";
/// Socket file mode on every unix platform (owner+group rw, others none): the access gate.
pub const SOCKET_MODE: u32 = 0o660;

/// Returns the default platform socket path or named pipe name.
pub fn default_socket_path() -> String {
    default_socket_path_for_platform().to_string()
}

/// Returns the IPC endpoint, honoring `FRACTURE_IPC` / legacy `ACCESS_PROXY_IPC` when set.
pub fn ipc_endpoint() -> String {
    read_env(FRACTURE_IPC, LEGACY_IPC).unwrap_or_else(default_socket_path)
}

#[cfg(target_os = "linux")]
fn default_socket_path_for_platform() -> &'static str {
    LINUX_SOCKET_PATH
}

#[cfg(all(unix, not(target_os = "linux")))]
fn default_socket_path_for_platform() -> &'static str {
    proxy_core::consts::service::UNIX_SOCKET_PATH
}

#[cfg(windows)]
fn default_socket_path_for_platform() -> &'static str {
    proxy_core::consts::service::WINDOWS_PIPE_NAME
}

#[cfg(all(not(unix), not(windows)))]
fn default_socket_path_for_platform() -> &'static str {
    proxy_core::consts::service::FALLBACK_SOCKET_PATH
}

/// Legacy IPC endpoints used before the Fracture brand rename (migration reference only).
pub mod legacy {
    #[cfg(unix)]
    pub const UNIX_SOCKET: &str = "/var/run/access-proxy.sock";

    #[cfg(windows)]
    pub const NAMED_PIPE: &str = r"\\.\pipe\AccessProxy";

    #[cfg(all(not(unix), not(windows)))]
    pub const UNIX_SOCKET: &str = "/tmp/access-proxy.sock";
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_endpoint_matches_the_platform_install_path() {
        #[cfg(target_os = "linux")]
        let expected = "/run/fracture/fracture.sock";
        #[cfg(all(unix, not(target_os = "linux")))]
        let expected = "/var/run/fracture.sock";
        #[cfg(windows)]
        let expected = r"\\.\pipe\Fracture";
        #[cfg(all(not(unix), not(windows)))]
        let expected = "/tmp/fracture.sock";

        assert_eq!(default_socket_path(), expected);
    }

    #[test]
    fn ipc_endpoint_falls_back_to_default() {
        std::env::remove_var(FRACTURE_IPC);
        std::env::remove_var(LEGACY_IPC);
        assert_eq!(ipc_endpoint(), default_socket_path());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_default_socket_is_writable_by_the_service_group() {
        assert_eq!(LINUX_SOCKET_GROUP, "fracture");
        assert_eq!(SOCKET_MODE, 0o660);
    }
}
