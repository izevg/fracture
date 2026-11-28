//! Default on-disk layout for the Fracture product (with legacy Access Proxy paths for migration).
//!
//! Each platform owns its layout in one module; the `cfg` selection happens only here.

use std::path::PathBuf;

#[cfg_attr(target_os = "macos", path = "macos.rs")]
#[cfg_attr(target_os = "windows", path = "windows.rs")]
#[cfg_attr(not(any(target_os = "macos", target_os = "windows")), path = "unix.rs")]
mod platform;

#[cfg(windows)]
pub use self::platform::{
    current_user_state_dir, default_program_files_bin_dir, legacy_current_user_state_dir,
    legacy_program_files_bin_dir,
};
pub use self::platform::{
    default_config_path, default_log_dir, default_state_dir, default_state_dir_for_config,
    legacy_config_path, legacy_log_dir, legacy_state_dir,
};

pub fn default_tunnel_snapshot_path() -> PathBuf {
    default_state_dir().join("tunnel-snapshot.json")
}

/// `state/` next to the config file (Windows and non-macOS unix layout).
#[cfg(not(target_os = "macos"))]
fn state_dir_beside(config_path: &std::path::Path) -> PathBuf {
    config_path
        .parent()
        .map(|parent| parent.join("state"))
        .unwrap_or_else(|| PathBuf::from("state"))
}
