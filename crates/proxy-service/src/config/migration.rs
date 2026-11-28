//! One-time migration from legacy Access Proxy on-disk layout to Fracture paths.

use std::path::{Path, PathBuf};

use proxy_ipc::paths::env::{read_env, FRACTURE_CONFIG, LEGACY_CONFIG};
use proxy_ipc::paths::product::{
    default_config_path, default_log_dir, default_state_dir_for_config, legacy_config_path,
    legacy_log_dir, legacy_state_dir,
};

/// Copies `legacy_path` to `new_path` when the new file is missing but the legacy file exists.
pub fn migrate_file_if_needed(new_path: &Path, legacy_path: &Path) -> std::io::Result<()> {
    if new_path.exists() || !legacy_path.is_file() {
        return Ok(());
    }

    if let Some(parent) = new_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    std::fs::copy(legacy_path, new_path)?;
    Ok(())
}

/// Copies legacy state directory contents into `new_dir` when the new directory is missing.
pub fn migrate_dir_contents_if_needed(new_dir: &Path, legacy_dir: &Path) -> std::io::Result<()> {
    if new_dir.exists() || !legacy_dir.is_dir() {
        return Ok(());
    }

    std::fs::create_dir_all(new_dir)?;

    for entry in std::fs::read_dir(legacy_dir)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dest = new_dir.join(entry.file_name());

        if file_type.is_dir() {
            copy_dir_all(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest)?;
        }
    }

    Ok(())
}

fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;

    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dest = dst.join(entry.file_name());

        if file_type.is_dir() {
            copy_dir_all(&entry.path(), &dest)?;
        } else {
            std::fs::copy(entry.path(), dest)?;
        }
    }

    Ok(())
}

/// First connection mode the platform supports when it is not the global default
/// (`Proxy`). Linux has no system-proxy adapter, so a fresh install starts in `Tunnel`
/// instead of a mode every connect would reject.
#[cfg(target_os = "linux")]
fn platform_initial_mode() -> Option<proxy_core::ConnectionMode> {
    Some(proxy_core::ConnectionMode::Tunnel)
}

#[cfg(not(target_os = "linux"))]
fn platform_initial_mode() -> Option<proxy_core::ConnectionMode> {
    None
}

/// Seed content for a config that does not exist yet. The mode line is written only
/// when the platform default differs from `Proxy`, and only here: an existing file's
/// mode is the user's choice (or an old default) and is never rewritten.
fn default_config_template(initial_mode: Option<proxy_core::ConnectionMode>) -> String {
    let mode_line = match initial_mode {
        Some(proxy_core::ConnectionMode::Tunnel) => "connection_mode = \"tunnel\"\n",
        Some(proxy_core::ConnectionMode::Proxy) | None => "",
    };
    format!(
        "local_port = {}\nmanaged_network_services = [\"Wi-Fi\"]\n{mode_line}",
        proxy_core::consts::net::DEFAULT_MIXED_PORT
    )
}

/// Writes the default config when the canonical path is missing (production parity with MSI seed).
pub fn seed_default_config_if_missing(config_path: &Path) -> std::io::Result<()> {
    if config_path.exists() {
        return Ok(());
    }

    if let Some(parent) = config_path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    std::fs::write(
        config_path,
        default_config_template(platform_initial_mode()),
    )?;
    Ok(())
}

/// Ensures canonical Fracture config/state/log directories exist on first service start (macOS prod).
pub fn ensure_production_layout() -> std::io::Result<()> {
    if read_env(FRACTURE_CONFIG, LEGACY_CONFIG).is_some() {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    {
        let config_path = default_config_path();
        if let Some(parent) = config_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::create_dir_all(proxy_ipc::paths::product::default_state_dir())?;
        std::fs::create_dir_all(default_log_dir())?;
    }

    Ok(())
}

/// Resolves the service config path from env override or default Fracture layout with legacy migration.
pub fn resolve_config_path() -> PathBuf {
    if let Some(path) = read_env(FRACTURE_CONFIG, LEGACY_CONFIG) {
        return PathBuf::from(path);
    }

    let new_path = default_config_path();
    let legacy_path = legacy_config_path();
    let _ = migrate_file_if_needed(&new_path, &legacy_path);
    new_path
}

/// Migrates legacy Access Proxy directories when canonical Fracture paths are still empty.
pub fn run_startup_migrations(config_path: &Path) -> std::io::Result<()> {
    if read_env(FRACTURE_CONFIG, LEGACY_CONFIG).is_some() {
        return Ok(());
    }

    let canonical_config = default_config_path();
    if config_path != canonical_config {
        return Ok(());
    }

    migrate_file_if_needed(&canonical_config, &legacy_config_path())?;
    migrate_dir_contents_if_needed(
        &default_state_dir_for_config(config_path),
        &legacy_state_dir(),
    )?;
    migrate_dir_contents_if_needed(&default_log_dir(), &legacy_log_dir())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn migrate_file_copies_when_new_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy = dir.path().join("legacy.toml");
        let new_path = dir.path().join("new").join("config.toml");
        fs::write(&legacy, "legacy-config").expect("write legacy");

        migrate_file_if_needed(&new_path, &legacy).expect("migrate");

        assert!(new_path.is_file());
        assert_eq!(
            fs::read_to_string(&new_path).expect("read"),
            "legacy-config"
        );
    }

    #[test]
    fn migrate_file_skips_when_new_exists() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy = dir.path().join("legacy.toml");
        let new_path = dir.path().join("config.toml");
        fs::write(&legacy, "legacy").expect("write legacy");
        fs::write(&new_path, "existing").expect("write new");

        migrate_file_if_needed(&new_path, &legacy).expect("migrate");

        assert_eq!(fs::read_to_string(&new_path).expect("read"), "existing");
    }

    #[test]
    fn migrate_dir_copies_contents_when_new_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let legacy_dir = dir.path().join("legacy-state");
        let new_dir = dir.path().join("new-state");
        fs::create_dir_all(legacy_dir.join("nested")).expect("mkdir");
        fs::write(legacy_dir.join("state.json"), r#"{"ok":true}"#).expect("write");
        fs::write(
            legacy_dir.join("nested/profile.json"),
            r#"{"enabled":false}"#,
        )
        .expect("write");

        migrate_dir_contents_if_needed(&new_dir, &legacy_dir).expect("migrate");

        assert_eq!(
            fs::read_to_string(new_dir.join("state.json")).unwrap(),
            r#"{"ok":true}"#
        );
        assert_eq!(
            fs::read_to_string(new_dir.join("nested/profile.json")).unwrap(),
            r#"{"enabled":false}"#
        );
        assert!(legacy_dir.join("nested/profile.json").is_file());
    }

    #[test]
    fn ensure_production_layout_noop_when_config_env_set() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config = dir.path().join("config.toml");
        std::env::set_var("FRACTURE_CONFIG", config.to_string_lossy().as_ref());
        ensure_production_layout().expect("layout");
        std::env::remove_var("FRACTURE_CONFIG");
    }

    #[test]
    fn seed_default_config_writes_when_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.toml");
        seed_default_config_if_missing(&config_path).expect("seed");
        assert!(config_path.is_file());
        let contents = fs::read_to_string(&config_path).expect("read");
        assert!(contents.contains("local_port"));
    }

    fn parse(template: &str) -> proxy_core::AppConfig {
        toml::from_str(template).expect("seed template must parse as AppConfig")
    }

    #[test]
    fn fresh_config_template_can_start_in_tunnel_mode() {
        let config = parse(&default_config_template(Some(
            proxy_core::ConnectionMode::Tunnel,
        )));
        assert_eq!(config.connection_mode, proxy_core::ConnectionMode::Tunnel);
        assert_eq!(
            config.local_port,
            proxy_core::consts::net::DEFAULT_MIXED_PORT
        );
    }

    #[test]
    fn fresh_config_template_without_platform_mode_keeps_proxy_default() {
        let template = default_config_template(None);
        assert!(!template.contains("connection_mode"));
        assert_eq!(
            parse(&template).connection_mode,
            proxy_core::ConnectionMode::Proxy
        );
    }

    #[test]
    fn seed_applies_platform_initial_mode_only_to_fresh_config() {
        let dir = tempfile::tempdir().expect("tempdir");
        let fresh = dir.path().join("fresh.toml");
        seed_default_config_if_missing(&fresh).expect("seed");
        let expected = platform_initial_mode().unwrap_or_default();
        assert_eq!(
            parse(&fs::read_to_string(&fresh).unwrap()).connection_mode,
            expected
        );

        // Old config files (explicit proxy, or no mode field at all) are never rewritten.
        for old in [
            "local_port = 12334\nconnection_mode = \"proxy\"\n",
            "local_port = 12334\n",
        ] {
            let path = dir.path().join("old.toml");
            fs::write(&path, old).unwrap();
            seed_default_config_if_missing(&path).expect("seed");
            assert_eq!(fs::read_to_string(&path).unwrap(), old);
            assert_eq!(
                parse(old).connection_mode,
                proxy_core::ConnectionMode::Proxy
            );
        }
    }

    #[test]
    fn v1_config_json_loads_as_proxy_mode() {
        let fixture = include_str!("../../tests/support/fixtures/config-v1.json");
        let config: proxy_core::AppConfig =
            serde_json::from_str(fixture).expect("v1 fixture must deserialize");
        assert_eq!(config.connection_mode, proxy_core::ConnectionMode::Proxy);
        assert_eq!(
            config.tunnel,
            proxy_core::config::model::TunnelSettings::default()
        );
        assert_eq!(
            config.local_port,
            proxy_core::consts::net::DEFAULT_MIXED_PORT
        );
    }

    #[test]
    fn run_startup_migrations_leaves_a_custom_config_alone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.toml");
        let config = "# custom settings\nlocal_port = 12500\n";
        fs::write(&config_path, config).expect("write config");

        run_startup_migrations(&config_path).expect("migrate");

        assert_eq!(
            fs::read_to_string(&config_path).expect("read config"),
            config
        );
    }
}
