//! Windows product paths (`%ProgramData%`, `%ProgramFiles%`, `%LOCALAPPDATA%`).

use std::path::{Path, PathBuf};

use super::state_dir_beside;

fn program_data() -> String {
    std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".to_string())
}

pub fn default_config_path() -> PathBuf {
    PathBuf::from(program_data())
        .join(proxy_core::consts::service::PRODUCT_DIR_WINDOWS)
        .join("config.toml")
}

pub fn legacy_config_path() -> PathBuf {
    PathBuf::from(program_data())
        .join("AccessProxy")
        .join("config.toml")
}

pub fn default_state_dir() -> PathBuf {
    PathBuf::from(program_data())
        .join(proxy_core::consts::service::PRODUCT_DIR_WINDOWS)
        .join("state")
}

pub fn default_state_dir_for_config(config_path: &Path) -> PathBuf {
    state_dir_beside(config_path)
}

pub fn legacy_state_dir() -> PathBuf {
    default_state_dir_for_config(&legacy_config_path())
}

pub fn default_log_dir() -> PathBuf {
    PathBuf::from(program_data())
        .join(proxy_core::consts::service::PRODUCT_DIR_WINDOWS)
        .join("logs")
}

pub fn legacy_log_dir() -> PathBuf {
    PathBuf::from(program_data())
        .join("AccessProxy")
        .join("logs")
}

pub fn default_program_files_bin_dir() -> PathBuf {
    let program_files =
        std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string());
    PathBuf::from(program_files)
        .join(proxy_core::consts::service::PRODUCT_DIR_WINDOWS)
        .join("bin")
}

pub fn legacy_program_files_bin_dir() -> PathBuf {
    let program_files =
        std::env::var("ProgramFiles").unwrap_or_else(|_| "C:\\Program Files".to_string());
    PathBuf::from(program_files).join("AccessProxy").join("bin")
}

pub fn current_user_state_dir() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join(proxy_core::consts::service::PRODUCT_DIR_WINDOWS)
        .join("state")
}

pub fn legacy_current_user_state_dir() -> PathBuf {
    std::env::var("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir())
        .join("AccessProxy")
        .join("state")
}
