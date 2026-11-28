//! macOS product paths (`/usr/local/...`).

use std::path::{Path, PathBuf};

pub fn default_config_path() -> PathBuf {
    PathBuf::from("/usr/local/etc")
        .join(proxy_core::consts::service::PRODUCT_DIR_UNIX)
        .join("config.toml")
}

pub fn legacy_config_path() -> PathBuf {
    PathBuf::from("/usr/local/etc/access-proxy/config.toml")
}

pub fn default_state_dir() -> PathBuf {
    PathBuf::from("/usr/local/var/lib").join(proxy_core::consts::service::PRODUCT_DIR_UNIX)
}

pub fn default_state_dir_for_config(_config_path: &Path) -> PathBuf {
    default_state_dir()
}

pub fn legacy_state_dir() -> PathBuf {
    PathBuf::from("/usr/local/var/lib/access-proxy")
}

pub fn default_log_dir() -> PathBuf {
    PathBuf::from("/usr/local/var/log").join(proxy_core::consts::service::PRODUCT_DIR_UNIX)
}

pub fn legacy_log_dir() -> PathBuf {
    PathBuf::from("/usr/local/var/log/access-proxy")
}
