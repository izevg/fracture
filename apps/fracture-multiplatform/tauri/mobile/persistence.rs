//! Persisted mobile foundation subscription storage (app-private data dir).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use tauri::{path::BaseDirectory, AppHandle, Manager};

use proxy_core::config::mobile::XraySessionSpec;
use proxy_core::relay::{Digest256, PublisherId};
use proxy_core::xray::connect::ProfileIdentity;
use serde::{Deserialize, Serialize};

use crate::mobile::{AndroidRouting, MobileOnboardingState, StoredMobileSubscription};

const SUBSCRIPTION_REL_PATH: &str = "mobile-foundation/subscription.json";
const MOBILE_ONBOARDING_REL_PATH: &str = "mobile-foundation/onboarding.json";
const ROUTING_REL_PATH: &str = "mobile-foundation/routing.json";
const SESSION_SPEC_REL_DIR: &str = "session";

/// Serializes spec write+prune+clear process-wide: overlapping starts (rapid OFF->ON, profile
/// switch) must never prune the spec another start just wrote.
static SESSION_SPEC_LOCK: Mutex<()> = Mutex::new(());

/// Test-only: paths in the order their writers finished under [`SESSION_SPEC_LOCK`].
#[cfg(test)]
static SESSION_SPEC_WRITE_ORDER: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

pub(crate) fn subscription_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(SUBSCRIPTION_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Failed to resolve subscription storage path: {error}"))
}

pub(super) fn atomic_write(path: &Path, contents: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| "Invalid subscription storage path".to_string())?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("Failed to create storage directory: {error}"))?;

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("subscription.json");
    let temp_path = parent.join(format!(".{file_name}.tmp"));

    {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)
            .map_err(|error| format!("Failed to open subscription temp file: {error}"))?;
        file.write_all(contents.as_bytes())
            .map_err(|error| format!("Failed to write subscription temp file: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("Failed to sync subscription temp file: {error}"))?;
    }

    fs::rename(&temp_path, path)
        .map_err(|error| format!("Failed to finalize subscription storage: {error}"))
}

pub fn write_subscription_file(
    path: &Path,
    stored: &StoredMobileSubscription,
) -> Result<(), String> {
    let json = serde_json::to_string_pretty(stored)
        .map_err(|error| format!("Failed to serialize subscription: {error}"))?;
    atomic_write(path, &json)
}

pub fn read_subscription_file(path: &Path) -> Result<Option<StoredMobileSubscription>, String> {
    if !path.exists() {
        return Ok(None);
    }

    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Failed to read subscription file: {error}"))?;
    let stored = serde_json::from_str(&contents)
        .map_err(|error| format!("Failed to deserialize subscription: {error}"))?;
    Ok(Some(stored))
}

pub fn save_subscription(app: &AppHandle, stored: &StoredMobileSubscription) -> Result<(), String> {
    let path = subscription_file_path(app)?;
    write_subscription_file(&path, stored)
}

pub fn load_subscription(app: &AppHandle) -> Result<Option<StoredMobileSubscription>, String> {
    let path = subscription_file_path(app)?;
    read_subscription_file(&path)
}

pub fn remove_subscription_file(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }

    fs::remove_file(path).map_err(|error| format!("Failed to remove subscription file: {error}"))
}

pub fn remove_subscription(app: &AppHandle) -> Result<(), String> {
    let path = subscription_file_path(app)?;
    remove_subscription_file(&path)
}

/// Scope of the user's relay consent for recovery of this verified session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayRecoveryGrant {
    pub subscription_url_hash: Digest256,
    pub subscription_digest: Digest256,
    pub profile_identity: ProfileIdentity,
    pub outbound_digest: Digest256,
    pub binding_id: PublisherId,
    pub binding_digest: Digest256,
    pub expires_at_unix_secs: i64,
}

/// Rust-owned typed relay intent paired with a persisted `XraySessionSpec` so Android startup,
/// reconnect, and sticky restart never infer relay necessity by scanning outbounds for `127.0.0.1`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelaySessionIntent {
    pub version: u32,
    pub session_id: String,
    pub relay_required: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub binding_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attempt_id: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deadline_unix_secs: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_grant: Option<RelayRecoveryGrant>,
}

impl RelaySessionIntent {
    #[must_use]
    pub fn direct(session_id: impl Into<String>) -> Self {
        Self {
            version: 1,
            session_id: session_id.into(),
            relay_required: false,
            binding_id: None,
            attempt_id: None,
            generation: None,
            deadline_unix_secs: None,
            recovery_grant: None,
        }
    }
}

/// Writes `<dir>/<session_id>.json` (0600 on unix, atomic) and removes every other
/// spec/intent file in `dir`, so exactly one spec (the active session) is ever on disk.
pub fn write_session_spec_file(dir: &Path, spec: &XraySessionSpec) -> Result<PathBuf, String> {
    let _guard = SESSION_SPEC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_session_spec_locked(dir, spec, None, true)
}

pub fn write_session_spec_with_intent_file(
    dir: &Path,
    spec: &XraySessionSpec,
    intent: &RelaySessionIntent,
) -> Result<PathBuf, String> {
    let _guard = SESSION_SPEC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_session_spec_locked(dir, spec, Some(intent), true)
}

/// Writes a candidate pair alongside the existing session until the service commits its CAS.
#[cfg(any(target_os = "android", test))]
pub(super) fn stage_recovery_session_spec(
    data_dir: &Path,
    spec: &XraySessionSpec,
    intent: &RelaySessionIntent,
) -> Result<PathBuf, String> {
    let _guard = SESSION_SPEC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    write_session_spec_locked(
        &data_dir.join(SESSION_SPEC_REL_DIR),
        spec,
        Some(intent),
        false,
    )
}

fn write_private_atomic(
    path: &Path,
    temp_path: &Path,
    json: &str,
    label: &str,
) -> Result<(), String> {
    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(temp_path)
            .map_err(|error| format!("Failed to open {label} temp file: {error}"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("Failed to restrict {label} file: {error}"))?;
        }
        file.write_all(json.as_bytes())
            .map_err(|error| format!("Failed to write {label}: {error}"))?;
        file.sync_all()
            .map_err(|error| format!("Failed to sync {label}: {error}"))?;
    }
    fs::rename(temp_path, path).map_err(|error| format!("Failed to finalize {label}: {error}"))
}

fn write_session_spec_locked(
    dir: &Path,
    spec: &XraySessionSpec,
    intent: Option<&RelaySessionIntent>,
    prune_existing: bool,
) -> Result<PathBuf, String> {
    let id = spec.session_id.as_str();
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err("Invalid Android session id".to_string());
    }
    fs::create_dir_all(dir)
        .map_err(|error| format!("Failed to create session directory: {error}"))?;

    let path = dir.join(format!("{id}.json"));
    let temp_path = dir.join(format!(".{id}.json.tmp"));
    let intent_path = dir.join(format!("{id}.intent.json"));
    let intent_temp = dir.join(format!(".{id}.intent.json.tmp"));
    if !prune_existing && (path.exists() || intent_path.exists()) {
        return Err("Recovery session id is already in use".to_string());
    }

    let write = || {
        let json = serde_json::to_string(spec)
            .map_err(|error| format!("Failed to serialize session spec: {error}"))?;
        write_private_atomic(&path, &temp_path, &json, "session spec")?;
        if let Some(intent) = intent {
            let intent_json = serde_json::to_string(intent)
                .map_err(|error| format!("Failed to serialize session relay intent: {error}"))?;
            write_private_atomic(&intent_path, &intent_temp, &intent_json, "session intent")?;
        }
        Ok(())
    };
    if let Err(error) = write() {
        if !prune_existing {
            for file in [&path, &temp_path, &intent_path, &intent_temp] {
                let _ = fs::remove_file(file);
            }
        }
        return Err(error);
    }
    if prune_existing {
        let mut keep = vec![path.as_path()];
        if intent.is_some() {
            keep.push(intent_path.as_path());
        }
        prune_session_specs(dir, &keep);
    }
    if !path.is_file() {
        return Err("Session spec vanished after write".to_string());
    }
    #[cfg(test)]
    SESSION_SPEC_WRITE_ORDER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .push(path.clone());
    Ok(path)
}

/// Best-effort: stale specs of finished sessions carry the full Xray config.
/// Caller must hold [`SESSION_SPEC_LOCK`].
fn prune_session_specs(dir: &Path, keep: &[&Path]) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !keep.contains(&path.as_path())
            && path
                .extension()
                .is_some_and(|ext| ext == "json" || ext == "tmp")
        {
            let _ = fs::remove_file(path);
        }
    }
}

/// Removes every session spec (subscription deleted / VPN stopped by user).
pub fn clear_session_specs(dir: &Path) {
    let _guard = SESSION_SPEC_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    prune_session_specs(dir, &[]);
}

pub fn session_spec_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(SESSION_SPEC_REL_DIR, BaseDirectory::AppData)
        .map_err(|error| format!("Failed to resolve session spec directory: {error}"))
}

pub fn save_session_spec(app: &AppHandle, spec: &XraySessionSpec) -> Result<PathBuf, String> {
    write_session_spec_file(&session_spec_dir(app)?, spec)
}

pub fn save_session_spec_with_intent(
    app: &AppHandle,
    spec: &XraySessionSpec,
    intent: &RelaySessionIntent,
) -> Result<PathBuf, String> {
    write_session_spec_with_intent_file(&session_spec_dir(app)?, spec, intent)
}

fn onboarding_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(MOBILE_ONBOARDING_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Failed to resolve onboarding storage path: {error}"))
}

pub fn write_onboarding_file(path: &Path, state: &MobileOnboardingState) -> Result<(), String> {
    let json = serde_json::to_string_pretty(state)
        .map_err(|error| format!("Failed to serialize onboarding: {error}"))?;
    atomic_write(path, &json)
}

pub fn read_onboarding_file(path: &Path) -> Result<Option<MobileOnboardingState>, String> {
    if !path.exists() {
        return Ok(None);
    }

    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Failed to read onboarding file: {error}"))?;
    let state = serde_json::from_str(&contents)
        .map_err(|error| format!("Failed to deserialize onboarding: {error}"))?;
    Ok(Some(state))
}

pub fn save_onboarding(app: &AppHandle, state: &MobileOnboardingState) -> Result<(), String> {
    let path = onboarding_file_path(app)?;
    write_onboarding_file(&path, state)
}

pub fn load_onboarding(app: &AppHandle) -> Result<Option<MobileOnboardingState>, String> {
    let path = onboarding_file_path(app)?;
    read_onboarding_file(&path)
}

pub fn remove_onboarding_file(path: &Path) -> Result<(), String> {
    if !path.exists() {
        return Ok(());
    }

    fs::remove_file(path).map_err(|error| format!("Failed to remove onboarding file: {error}"))
}

pub fn remove_onboarding(app: &AppHandle) -> Result<(), String> {
    let path = onboarding_file_path(app)?;
    remove_onboarding_file(&path)
}

fn routing_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(ROUTING_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Failed to resolve routing storage path: {error}"))
}

pub fn write_routing_file(path: &Path, routing: &AndroidRouting) -> Result<(), String> {
    let json = serde_json::to_string_pretty(routing)
        .map_err(|error| format!("Failed to serialize routing: {error}"))?;
    atomic_write(path, &json)
}

pub fn read_routing_file(path: &Path) -> Result<Option<AndroidRouting>, String> {
    if !path.exists() {
        return Ok(None);
    }

    let contents = fs::read_to_string(path)
        .map_err(|error| format!("Failed to read routing file: {error}"))?;
    let routing = serde_json::from_str(&contents)
        .map_err(|error| format!("Failed to deserialize routing: {error}"))?;
    Ok(Some(routing))
}

pub fn save_routing(app: &AppHandle, routing: &AndroidRouting) -> Result<(), String> {
    let path = routing_file_path(app)?;
    write_routing_file(&path, routing)
}

/// Missing file means "no rules": returns the default (empty) routing.
pub fn load_routing(app: &AppHandle) -> Result<AndroidRouting, String> {
    let path = routing_file_path(app)?;
    Ok(read_routing_file(&path)?.unwrap_or_default())
}

#[cfg(target_os = "android")]
pub(super) fn load_routing_at(data_dir: &Path) -> Result<AndroidRouting, String> {
    Ok(read_routing_file(&data_dir.join(ROUTING_REL_PATH))?.unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mobile::AndroidConfigPreview;
    use proxy_core::profile::features::SubscriptionCapabilities;

    fn sample_spec(session_id: &str) -> XraySessionSpec {
        XraySessionSpec {
            config_json: "{\"log\":{}}".to_string(),
            preflight_config_json: "{\"log\":{}}".to_string(),
            inbound_tag: proxy_core::consts::net::TUNNEL_INBOUND_TAG.to_string(),
            mtu: 9000,
            dns_servers: vec!["1.1.1.1".to_string()],
            tun_address_v4: "10.8.0.2".to_string(),
            tun_address_v6: None,
            log_level: "info".to_string(),
            session_id: session_id.to_string(),
            active_outbound: Some("proxy".to_string()),
            relay_egress_targets: Vec::new(),
            relay_egress_budget: None,
        }
    }

    fn temp_session_dir() -> PathBuf {
        std::env::temp_dir().join(format!("fracture-session-{}", uuid::Uuid::new_v4()))
    }

    #[test]
    fn session_spec_file_roundtrips_camel_case_and_is_private() {
        let dir = temp_session_dir();
        let spec = sample_spec("11111111-1111-4111-8111-111111111111");
        let path = write_session_spec_file(&dir, &spec).expect("write spec");

        assert_eq!(path, dir.join("11111111-1111-4111-8111-111111111111.json"));
        let value: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("read")).expect("json");
        assert!(value.get("metricsPort").is_none());
        assert_eq!(value["activeOutbound"], "proxy");
        let restored: XraySessionSpec = serde_json::from_value(value).expect("spec");
        assert_eq!(restored, spec);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_spec_write_prunes_previous_sessions_and_temp_leftovers() {
        let dir = temp_session_dir();
        let first =
            write_session_spec_file(&dir, &sample_spec("aaaaaaaa-0000-4000-8000-000000000001"))
                .expect("first");
        fs::write(dir.join(".stale.json.tmp"), "x").expect("stale tmp");
        let second =
            write_session_spec_file(&dir, &sample_spec("aaaaaaaa-0000-4000-8000-000000000002"))
                .expect("second");

        assert!(!first.exists());
        assert!(second.exists());
        assert!(!dir.join(".stale.json.tmp").exists());

        clear_session_specs(&dir);
        assert!(!second.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn concurrent_session_spec_writes_leave_only_last_writer_file() {
        const WRITERS: usize = 16;
        let dir = temp_session_dir();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(WRITERS));
        let handles: Vec<_> = (0..WRITERS)
            .map(|i| {
                let dir = dir.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let spec = sample_spec(&format!("bbbbbbbb-0000-4000-8000-{i:012}"));
                    barrier.wait();
                    write_session_spec_file(&dir, &spec).expect("write")
                })
            })
            .collect();
        let returned: Vec<PathBuf> = handles
            .into_iter()
            .map(|h| h.join().expect("join"))
            .collect();
        assert_eq!(returned.len(), WRITERS);

        let last = SESSION_SPEC_WRITE_ORDER
            .lock()
            .unwrap()
            .iter()
            .rev()
            .find(|p| p.starts_with(&dir))
            .cloned()
            .expect("order log");
        let remaining: Vec<PathBuf> = fs::read_dir(&dir)
            .expect("dir")
            .flatten()
            .map(|e| e.path())
            .collect();
        assert_eq!(
            remaining,
            vec![last.clone()],
            "exactly the last writer's file remains"
        );
        assert!(returned.contains(&last));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_spec_rejects_path_like_session_id() {
        let dir = temp_session_dir();
        assert!(write_session_spec_file(&dir, &sample_spec("../evil")).is_err());
        assert!(write_session_spec_file(&dir, &sample_spec("")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    fn sample_subscription() -> StoredMobileSubscription {
        StoredMobileSubscription {
            content: "vless://uuid@example.com:443#test".to_string(),
            port: 12_334,
            preview: AndroidConfigPreview {
                profile_count: 1,
                inbound_tag: proxy_core::consts::net::TUNNEL_INBOUND_TAG.to_string(),
                inbound_protocol: "tun".to_string(),
                skipped_errors: vec![],
                capabilities: SubscriptionCapabilities::default(),
                selected_profile_tag: None,
                profile_selection_notice: None,
            },
            source_kind: "body".to_string(),
            subscription_url: None,
            selected_profile_tag: None,
        }
    }

    #[test]
    fn stored_mobile_subscription_serde_roundtrip() {
        let stored = sample_subscription();
        let json = serde_json::to_string(&stored).expect("serialize subscription");
        let restored: StoredMobileSubscription =
            serde_json::from_str(&json).expect("deserialize subscription");

        assert_eq!(restored.content, stored.content);
        assert_eq!(restored.port, stored.port);
        assert_eq!(restored.preview.profile_count, stored.preview.profile_count);
        assert_eq!(restored.source_kind, stored.source_kind);
        assert_eq!(restored.subscription_url, stored.subscription_url);
        assert_eq!(restored.selected_profile_tag, stored.selected_profile_tag);
    }

    #[test]
    fn stored_mobile_subscription_deserializes_without_selected_profile_tag() {
        let legacy_json = r#"{
            "content": "vless://uuid@example.com:443#test",
            "port": __PORT__,
            "preview": {
                "profile_count": 1,
                "inbound_tag": "__TAG__",
                "inbound_protocol": "tun",
                "skipped_errors": []
            },
            "source_kind": "body",
            "subscription_url": null
        }"#
        .replace(
            "__PORT__",
            &proxy_core::consts::net::DEFAULT_MIXED_PORT.to_string(),
        )
        .replace("__TAG__", proxy_core::consts::net::TUNNEL_INBOUND_TAG);

        let restored: StoredMobileSubscription =
            serde_json::from_str(&legacy_json).expect("deserialize legacy subscription");
        assert!(restored.selected_profile_tag.is_none());
        assert_eq!(
            restored.preview.capabilities,
            SubscriptionCapabilities::default()
        );
    }

    #[test]
    fn stored_mobile_subscription_url_source_persists_url_not_body_field() {
        let stored = StoredMobileSubscription {
            content: "fetched-body".to_string(),
            port: 12_334,
            preview: sample_subscription().preview,
            source_kind: "url".to_string(),
            subscription_url: Some("https://example.com/sub".to_string()),
            selected_profile_tag: None,
        };

        let json = serde_json::to_string(&stored).expect("serialize subscription");
        let restored: StoredMobileSubscription =
            serde_json::from_str(&json).expect("deserialize subscription");

        assert_eq!(restored.source_kind, "url");
        assert_eq!(
            restored.subscription_url.as_deref(),
            Some("https://example.com/sub")
        );
        assert_eq!(restored.content, "fetched-body");
    }

    #[test]
    fn write_and_read_subscription_file_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!(
            "fracture-mobile-persistence-test-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let path = temp_dir.join("subscription.json");

        let stored = sample_subscription();
        write_subscription_file(&path, &stored).expect("write subscription");
        let loaded = read_subscription_file(&path)
            .expect("read subscription")
            .expect("subscription should exist");

        assert_eq!(loaded.port, stored.port);
        assert_eq!(loaded.source_kind, stored.source_kind);
        assert_eq!(loaded.content, stored.content);

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn remove_subscription_file_is_idempotent_when_missing() {
        let temp_dir = std::env::temp_dir().join(format!(
            "fracture-mobile-persistence-remove-missing-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let path = temp_dir.join("subscription.json");

        remove_subscription_file(&path).expect("remove missing file should succeed");
        assert!(!path.exists());

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn remove_subscription_file_deletes_existing_subscription() {
        let temp_dir = std::env::temp_dir().join(format!(
            "fracture-mobile-persistence-remove-existing-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let path = temp_dir.join("subscription.json");

        write_subscription_file(&path, &sample_subscription()).expect("write subscription");
        assert!(path.exists());

        remove_subscription_file(&path).expect("remove existing file");
        assert!(!path.exists());

        remove_subscription_file(&path).expect("second remove should be idempotent");
        assert!(!path.exists());

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn onboarding_file_roundtrip() {
        let temp_dir = std::env::temp_dir().join(format!(
            "fracture-mobile-onboarding-roundtrip-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let path = temp_dir.join("onboarding.json");

        let state = MobileOnboardingState {
            completed_at: Some("2026-06-18T12:00:00Z".to_string()),
            dismissed_at: None,
            wizard_step: Some("subscription".to_string()),
            ..Default::default()
        };

        write_onboarding_file(&path, &state).expect("write onboarding");
        let loaded = read_onboarding_file(&path)
            .expect("read onboarding")
            .expect("onboarding should exist");

        assert_eq!(loaded.completed_at, state.completed_at);
        assert_eq!(loaded.dismissed_at, state.dismissed_at);
        assert_eq!(loaded.wizard_step, state.wizard_step);

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn onboarding_remove_is_idempotent() {
        let temp_dir = std::env::temp_dir().join(format!(
            "fracture-mobile-onboarding-remove-{}",
            uuid::Uuid::new_v4()
        ));
        fs::create_dir_all(&temp_dir).expect("create temp dir");
        let path = temp_dir.join("onboarding.json");

        remove_onboarding_file(&path).expect("remove missing onboarding should succeed");
        assert!(!path.exists());

        write_onboarding_file(
            &path,
            &MobileOnboardingState {
                wizard_step: Some("welcome".to_string()),
                ..Default::default()
            },
        )
        .expect("write onboarding");
        assert!(path.exists());

        remove_onboarding_file(&path).expect("remove existing onboarding");
        assert!(!path.exists());

        remove_onboarding_file(&path).expect("second remove should be idempotent");
        assert!(!path.exists());

        let _ = fs::remove_dir_all(temp_dir);
    }

    #[test]
    fn routing_file_roundtrip_and_missing_is_none() {
        let dir = std::env::temp_dir().join(format!("fracture-routing-{}", std::process::id()));
        let path = dir.join("mobile-foundation/routing.json");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(read_routing_file(&path).expect("read missing").is_none());

        let routing = AndroidRouting {
            whitelist: vec!["proxy.example.com".to_string()],
            bypass: vec!["10.20.0.0/16".to_string(), "bank.example".to_string()],
            transport_tuning: proxy_core::TransportTuningConfig::default(),
        };
        write_routing_file(&path, &routing).expect("write routing");
        let restored = read_routing_file(&path).expect("read").expect("present");
        assert_eq!(restored, routing);

        std::fs::write(&path, "{ not json").expect("corrupt");
        assert!(read_routing_file(&path).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn routing_file_deserializes_partial_json_with_defaults() {
        let restored: AndroidRouting =
            serde_json::from_str(r#"{"bypass":["a.example"]}"#).expect("partial");
        assert!(restored.whitelist.is_empty());
        assert_eq!(restored.bypass, vec!["a.example".to_string()]);
    }

    #[test]
    fn relay_session_intent_round_trips_recovery_scope() {
        let legacy = serde_json::json!({
            "version": 1,
            "sessionId": "session-a",
            "relayRequired": true,
            "bindingId": "relay-a",
            "deadlineUnixSecs": 2_000
        });
        let mut expected = legacy.clone();
        expected["recoveryGrant"] = serde_json::json!({
            "subscriptionUrlHash": "1".repeat(64),
            "subscriptionDigest": "2".repeat(64),
            "profileIdentity": "3".repeat(64),
            "outboundDigest": "4".repeat(64),
            "bindingId": "relay-a",
            "bindingDigest": "5".repeat(64),
            "expiresAtUnixSecs": 2_000
        });

        let read_granted: RelaySessionIntent = serde_json::from_value(expected.clone()).unwrap();
        let read_legacy: RelaySessionIntent = serde_json::from_value(legacy.clone()).unwrap();
        let granted = serde_json::to_value(read_granted).unwrap();
        let without_grant = serde_json::to_value(read_legacy).unwrap();

        assert_eq!(granted, expected);
        assert_eq!(without_grant, legacy);
    }

    #[test]
    fn relay_session_intent_persists_with_0600_and_prunes_stale_sessions() {
        let dir =
            std::env::temp_dir().join(format!("fracture-intent-spec-{}", uuid::Uuid::new_v4()));
        let spec_a = XraySessionSpec {
            config_json: "{}".into(),
            preflight_config_json: "{}".into(),
            inbound_tag: "tun-in".into(),
            mtu: 9000,
            dns_servers: vec!["1.1.1.1".into()],
            tun_address_v4: "10.8.0.2".into(),
            tun_address_v6: None,
            log_level: "info".into(),
            session_id: "sess-a".into(),
            active_outbound: Some("proxy-1".into()),
            relay_egress_targets: Vec::new(),
            relay_egress_budget: None,
        };
        let intent_a = RelaySessionIntent {
            version: 1,
            session_id: "sess-a".into(),
            relay_required: true,
            binding_id: Some("vk-1".into()),
            attempt_id: Some(7),
            generation: Some(3),
            deadline_unix_secs: Some(2_000),
            recovery_grant: None,
        };
        write_session_spec_with_intent_file(&dir, &spec_a, &intent_a).expect("write A");
        let intent_path_a = dir.join("sess-a.intent.json");
        assert!(intent_path_a.is_file());

        let loaded_a: RelaySessionIntent =
            serde_json::from_str(&fs::read_to_string(&intent_path_a).unwrap()).unwrap();
        assert_eq!(loaded_a, intent_a);

        let mut spec_b = spec_a.clone();
        spec_b.session_id = "sess-b".into();
        let intent_b = RelaySessionIntent::direct("sess-b");
        write_session_spec_with_intent_file(&dir, &spec_b, &intent_b).expect("write Direct B");
        assert!(!dir.join("sess-a.json").exists());
        assert!(!intent_path_a.exists());
        let loaded_b: RelaySessionIntent =
            serde_json::from_str(&fs::read_to_string(dir.join("sess-b.intent.json")).unwrap())
                .unwrap();
        assert!(!loaded_b.relay_required);
        assert!(loaded_b.recovery_grant.is_none());

        let _ = fs::remove_dir_all(&dir);
    }
}
