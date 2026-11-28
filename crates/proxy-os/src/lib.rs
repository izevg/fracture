pub mod error;
pub mod exec;
pub mod model;
pub mod route;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(any(target_os = "windows", test))]
mod windows;

#[cfg(any(target_os = "linux", test))]
mod linux;

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod unsupported;

#[cfg(target_os = "windows")]
pub use windows::interface_alias_exists;

#[cfg(all(target_os = "linux", feature = "gnome-session"))]
pub use linux::gnome::GnomeProxySession;

pub use error::{CommandFailureKind, OsProxyError, RouteErrorKind, RouteOperation};
use model::adapter::SystemProxyAdapter;
pub use route::{
    apply_tunnel_routes, clear_tunnel_snapshot, create_tunnel_route_adapter,
    default_tunnel_snapshot_path, load_tunnel_snapshot, restore_tunnel_snapshot_file,
    save_tunnel_snapshot, DnsSnapshot, MacosDnsServiceSnapshot, PhysicalRoute, RouteEntry,
    TunnelDnsBackend, TunnelRouteAdapter, TunnelRoutePlan, TunnelRouteSnapshot,
    TunnelSnapshotState, TUNNEL_SNAPSHOT_FILENAME, TUNNEL_SNAPSHOT_VERSION,
};

/// Creates the platform-specific [`SystemProxyAdapter`] implementation.
///
/// On macOS, `manage_winhttp` is ignored and `state_dir` controls where the
/// pre-enable proxy snapshot JSON is stored (`proxy-snapshot.json`). On Windows,
/// `state_dir` controls the same snapshot path for WinINET/WinHTTP state.
pub fn create_adapter(
    managed_services: Vec<String>,
    manage_winhttp: bool,
    state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    create_platform_adapter(managed_services, manage_winhttp, state_dir)
}

/// Creates a current-user proxy adapter for operations that must run in the
/// interactive user's context, such as Windows WinINET/HKCU.
pub fn create_current_user_adapter(
    state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    create_current_user_platform_adapter(state_dir)
}

#[cfg(target_os = "macos")]
fn create_platform_adapter(
    managed_services: Vec<String>,
    _manage_winhttp: bool,
    state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    let snapshot_path = state_dir.map(|dir| dir.join("proxy-snapshot.json"));
    Box::new(macos::MacOsProxyAdapter::new(
        managed_services,
        snapshot_path,
    ))
}

#[cfg(target_os = "windows")]
fn create_platform_adapter(
    managed_services: Vec<String>,
    manage_winhttp: bool,
    state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    let snapshot_path = state_dir.map(|dir| dir.join("proxy-snapshot.json"));
    Box::new(windows::WindowsProxyAdapter::new(
        managed_services,
        manage_winhttp,
        snapshot_path,
    ))
}

#[cfg(target_os = "windows")]
fn create_current_user_platform_adapter(
    state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    let snapshot_path = state_dir.map(|dir| dir.join("proxy-snapshot.json"));
    Box::new(windows::WindowsProxyAdapter::for_current_user(
        snapshot_path,
    ))
}

#[cfg(not(target_os = "windows"))]
fn create_current_user_platform_adapter(
    state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    create_platform_adapter(Vec::new(), false, state_dir)
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn create_platform_adapter(
    managed_services: Vec<String>,
    manage_winhttp: bool,
    _state_dir: Option<std::path::PathBuf>,
) -> Box<dyn SystemProxyAdapter> {
    Box::new(unsupported::UnsupportedProxyAdapter::new(
        managed_services,
        manage_winhttp,
    ))
}

/// Mixed-inbound port used by adapter unit tests (product default).
#[cfg(test)]
pub(crate) const TEST_PORT: u16 = proxy_core::consts::net::DEFAULT_MIXED_PORT;
