//! Linux / other unix product paths (`/etc`, `/var/log`).

use std::path::{Path, PathBuf};

use super::state_dir_beside;

pub fn default_config_path() -> PathBuf {
    PathBuf::from("/etc")
        .join(proxy_core::consts::service::PRODUCT_DIR_UNIX)
        .join("config.toml")
}

pub fn legacy_config_path() -> PathBuf {
    PathBuf::from("/etc/access-proxy/config.toml")
}

pub fn default_state_dir() -> PathBuf {
    default_state_dir_for_config(&default_config_path())
}

pub fn default_state_dir_for_config(config_path: &Path) -> PathBuf {
    state_dir_beside(config_path)
}

pub fn legacy_state_dir() -> PathBuf {
    default_state_dir_for_config(&legacy_config_path())
}

pub fn default_log_dir() -> PathBuf {
    PathBuf::from("/var/log").join(proxy_core::consts::service::PRODUCT_DIR_UNIX)
}

pub fn legacy_log_dir() -> PathBuf {
    PathBuf::from("/var/log/access-proxy")
}
