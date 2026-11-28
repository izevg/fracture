//! TOML persistence for [`AppConfig`](proxy_core::AppConfig).

use std::fs;
use std::path::Path;

use proxy_core::{AppConfig, SubscriptionSource};

#[derive(Debug, thiserror::Error)]
pub enum ConfigStoreError {
    #[error("failed to read config: {0}")]
    Io(#[from] std::io::Error),
    #[error("failed to parse config TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("failed to serialize config TOML: {0}")]
    Serialize(#[from] toml::ser::Error),
}

pub fn load(path: &Path) -> Result<AppConfig, ConfigStoreError> {
    load_with_migration(path).map(|(config, _)| config)
}

/// Loads the config and reports whether a legacy migration changed it, so the caller can
/// clear derived caches and persist the migrated form once.
pub fn load_with_migration(path: &Path) -> Result<(AppConfig, bool), ConfigStoreError> {
    let contents = fs::read_to_string(path)?;
    let mut config: AppConfig = toml::from_str(&contents)?;
    let migrated = migrate_legacy_local_file(&mut config);
    Ok((config, migrated))
}

/// Visible reason stored when a legacy `LocalFile` source is dropped on load.
pub const LOCAL_FILE_MIGRATION_NOTICE: &str =
    "Subscription source was a local file path, which the service no longer reads; \
     re-install the subscription from the app.";

/// Legacy configs may carry `LocalFile`, which the privileged service must never open
/// (client-controlled path). Clear the source and surface a `last_error` so the user
/// re-installs it, instead of `UpdateSubscription` failing forever.
pub fn migrate_legacy_local_file(config: &mut AppConfig) -> bool {
    if !matches!(
        config.subscription_source,
        Some(SubscriptionSource::LocalFile { .. })
    ) {
        return false;
    }
    config.clear_subscription();
    config.subscription_metadata.last_error = Some(LOCAL_FILE_MIGRATION_NOTICE.to_string());
    true
}

/// Persists configuration to disk.
pub fn save(path: &Path, config: &AppConfig) -> Result<(), ConfigStoreError> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let contents = toml::to_string_pretty(config)?;
    fs::write(path, contents)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::AppConfig;

    #[test]
    fn load_migrates_legacy_local_file_source() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let config = AppConfig {
            subscription_source: Some(SubscriptionSource::LocalFile {
                path: "/etc/passwd".to_string(),
            }),
            ..Default::default()
        };
        save(&path, &config).expect("save");
        let loaded = load(&path).expect("load");
        assert!(loaded.subscription_source.is_none());
        assert_eq!(
            loaded.subscription_metadata.last_error.as_deref(),
            Some(LOCAL_FILE_MIGRATION_NOTICE)
        );
    }

    #[test]
    fn migration_resets_dependent_state_and_is_persisted_once() {
        use proxy_core::xray::tuning::TransportTuningProfile;
        use proxy_core::TransportTuningConfig;
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let tuning = TransportTuningConfig {
            profile: TransportTuningProfile::Conservative,
            ..Default::default()
        };
        let config = AppConfig {
            subscription_source: Some(SubscriptionSource::LocalFile {
                path: "/x".to_string(),
            }),
            selected_profile_tag: Some("tag".to_string()),
            transport_tuning: tuning,
            ..Default::default()
        };
        save(&path, &config).expect("save");
        let (loaded, migrated) = load_with_migration(&path).expect("load");
        assert!(migrated);
        assert!(loaded.subscription_source.is_none());
        assert!(loaded.selected_profile_tag.is_none());
        assert_eq!(loaded.transport_tuning, TransportTuningConfig::default());
        assert_eq!(
            loaded.subscription_metadata.last_error.as_deref(),
            Some(LOCAL_FILE_MIGRATION_NOTICE)
        );
        save(&path, &loaded).expect("persist");
        let (_, migrated_again) = load_with_migration(&path).expect("reload");
        assert!(!migrated_again);
    }

    #[test]
    fn save_and_load_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let config = AppConfig::default();

        save(&path, &config).expect("save");
        let loaded = load(&path).expect("load");

        assert_eq!(loaded.local_port, config.local_port);
        assert_eq!(
            loaded.managed_network_services,
            config.managed_network_services
        );
    }
}
