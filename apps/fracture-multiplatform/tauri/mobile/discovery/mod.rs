//! Mobile subscription discovery, secure relay manifest persistence (0600),
//! and revocation/expiry enforcement backed by `proxy_core::relay`.

pub mod http;
pub mod keystore;
pub mod plan;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use proxy_core::relay::{
    subscription_digest, validate_revision_transition, BindingSummary, Digest256, ManifestV1,
    RelayError,
};
use reqwest::Url;
use serde::{Deserialize, Serialize};
use tauri::{path::BaseDirectory, AppHandle, Manager};

use crate::mobile::{persistence, StoredMobileSubscription};

const RELAY_MANIFEST_REL_PATH: &str = "mobile-foundation/relay-manifest.json";
const RELAY_WATERMARK_REL_PATH: &str = "mobile-foundation/relay-watermark.json";

// Remember withdrawals even when the process temporarily cannot write its private directory.
static MANIFEST_IO_LOCK: Mutex<BTreeSet<PathBuf>> = Mutex::new(BTreeSet::new());

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DiscoveryError {
    #[error(transparent)]
    Relay(#[from] RelayError),
    #[error("Capabilities discovery requires HTTPS origin")]
    HttpsRequired,
    #[error("Multiple Fracture-Capabilities headers are forbidden")]
    DuplicateCapabilitiesHeader,
    #[error("Second GET redirect is forbidden by discovery contract")]
    RedirectForbidden,
    #[error("Subscription discovery access revoked (HTTP {0})")]
    Revoked(u16),
    #[error("Discovery HTTP error (status {0})")]
    HttpStatus(u16),
    #[error("Discovery transport error: {0}")]
    Transport(String),
    #[error("Discovery response exceeded size or content-type limits")]
    InvalidResponseFormat,
    #[error("Storage error: {0}")]
    Storage(String),
}

/// Persisted private envelope stored under app-private 0600 storage.
/// Holds full `ManifestV1` (including provider secrets); never exposed to UI/IPC/logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredRelayManifest {
    pub source_url: String,
    pub origin: String,
    pub raw_manifest_json: String,
    pub raw_subscription_digest: Digest256,
    pub manifest: ManifestV1,
    #[serde(default)]
    pub updated_at_unix: i64,
}

/// Redacted public summary safe for UI, status, and logs (zero secrets).
#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayManifestSummary {
    pub revision: u64,
    pub expires_at: i64,
    pub profile_count: usize,
    pub bindings: Vec<RelayProfileBindingSummary>,
}

#[allow(dead_code)]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RelayProfileBindingSummary {
    pub profile_identity: String,
    pub node_id: String,
    #[serde(flatten)]
    pub binding: BindingSummary,
}

impl StoredRelayManifest {
    /// Returns true if the stored manifest has not passed its `expires_at` deadline.
    #[must_use]
    pub fn is_valid_at(&self, now_unix: i64) -> bool {
        self.manifest.expires_at > now_unix
    }

    #[allow(dead_code)]
    #[must_use]
    pub fn summary(&self) -> RelayManifestSummary {
        let mut bindings = Vec::new();
        for profile in &self.manifest.profiles {
            for binding in &profile.transports {
                let mut summary = binding.redacted_summary();
                summary.expires_at = summary.expires_at.min(self.manifest.expires_at);
                bindings.push(RelayProfileBindingSummary {
                    profile_identity: profile.profile_identity.as_str().to_string(),
                    node_id: profile.node_id.as_str().to_string(),
                    binding: summary,
                });
            }
        }
        RelayManifestSummary {
            revision: self.manifest.revision,
            expires_at: self.manifest.expires_at,
            profile_count: self.manifest.profiles.len(),
            bindings,
        }
    }
}

fn manifest_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(RELAY_MANIFEST_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Failed to resolve relay manifest path: {error}"))
}

fn watermark_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(RELAY_WATERMARK_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Failed to resolve relay watermark path: {error}"))
}

/// Durable monotonic watermark persisted separately from the active ciphertext bundle so
/// DirectOnly downgrades, 401/403 revocations, deletions, and sealed-file rollbacks cannot
/// reset the monotonic revision baseline or wall-clock monotonic anchor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RevisionWatermark {
    pub highest_revision: u64,
    pub manifest_sha256: Digest256,
    pub updated_at_unix: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveryWatermarks {
    pub version: u32,
    pub min_bundle_seq: u64,
    pub highest_clock_unix: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bundle_sha256: Option<Digest256>,
    #[serde(default)]
    pub sources: BTreeMap<String, RevisionWatermark>,
}

impl Default for DiscoveryWatermarks {
    fn default() -> Self {
        Self {
            version: 1,
            min_bundle_seq: 0,
            highest_clock_unix: 0,
            bundle_sha256: None,
            sources: BTreeMap::new(),
        }
    }
}

/// Unified atomic discovery payload sealed in one Android Keystore transaction: holds the
/// stored subscription (source URL + body + preview), optional bound relay manifest, and exact
/// body digest so split-brain between A/B credentials and bodies is impossible.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiscoveryBundle {
    pub version: u32,
    pub seq: u64,
    pub subscription: Option<StoredMobileSubscription>,
    pub manifest: Option<StoredRelayManifest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_digest: Option<Digest256>,
}

#[derive(Debug, Clone)]
pub struct LoadedDiscoveryState {
    pub subscription: Option<StoredMobileSubscription>,
    pub manifest: Option<StoredRelayManifest>,
    pub watermarks: DiscoveryWatermarks,
    storage: DiscoveryStorage,
}

impl LoadedDiscoveryState {
    pub(super) fn relay_clock_floor_unix(&self) -> i64 {
        self.watermarks.highest_clock_unix.max(
            self.manifest
                .as_ref()
                .map_or(0, |manifest| manifest.updated_at_unix),
        )
    }

    pub(super) fn usable_manifest_at(&self, now_unix: i64) -> Option<&StoredRelayManifest> {
        self.manifest.as_ref().filter(|manifest| {
            now_unix >= self.relay_clock_floor_unix() && manifest.is_valid_at(now_unix)
        })
    }

    fn clear_active_snapshot(&mut self) {
        self.subscription = None;
        self.manifest = None;
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DiscoveryStorage {
    Committed,
    Prepared,
    MissingHistory,
}

pub enum DiscoveryTransaction<'a> {
    SaveSubscription {
        subscription: &'a StoredMobileSubscription,
        manifest: Option<&'a StoredRelayManifest>,
    },
    RevokeActiveManifest {
        source_url: &'a str,
    },
    DeleteAll,
}

use self::keystore::{AppRelaySecretBox, RelaySecretBox, SealedManifestEnvelope};

#[must_use]
pub fn canonical_url_hash(url: &str) -> String {
    canonical_url_digest(url).into()
}

#[must_use]
pub(super) fn canonical_url_digest(url: &str) -> Digest256 {
    let trimmed = url.trim();
    let normalized = Url::parse(trimmed).map_or_else(
        |_| trimmed.to_string(),
        |parsed| parsed.as_str().to_string(),
    );
    subscription_digest(normalized.as_bytes())
}

fn write_sealed_temp_file<T: Serialize>(
    temp_path: &Path,
    value: &T,
    secret_box: &dyn RelaySecretBox,
) -> Result<Digest256, DiscoveryError> {
    let plaintext =
        serde_json::to_string(value).map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    let sealed = secret_box
        .seal(&plaintext)
        .map_err(DiscoveryError::Storage)?;
    if !sealed.is_valid_format() {
        return Err(DiscoveryError::Storage(
            "Invalid sealed manifest envelope format".to_string(),
        ));
    }
    let sealed_json =
        serde_json::to_string(&sealed).map_err(|e| DiscoveryError::Storage(e.to_string()))?;

    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(temp_path)
        .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        file.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    }
    file.write_all(sealed_json.as_bytes())
        .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    file.sync_all()
        .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    Ok(subscription_digest(sealed_json.as_bytes()))
}

fn read_sealed_json_file<T: for<'de> Deserialize<'de>>(
    path: &Path,
    secret_box: &dyn RelaySecretBox,
) -> Result<Option<(T, Digest256)>, DiscoveryError> {
    let contents = match fs::read(path) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(DiscoveryError::Storage(error.to_string())),
    };
    let Ok(envelope) = serde_json::from_slice::<SealedManifestEnvelope>(&contents) else {
        return Ok(None);
    };
    if !envelope.is_valid_format() {
        return Ok(None);
    }
    let Ok(plaintext_json) = secret_box.unseal(&envelope) else {
        return Ok(None);
    };
    let Ok(value) = serde_json::from_str::<T>(&plaintext_json) else {
        return Ok(None);
    };
    Ok(Some((value, subscription_digest(&contents))))
}

fn prepared_path(path: &Path) -> Result<PathBuf, DiscoveryError> {
    let file_name = path
        .file_name()
        .ok_or_else(|| DiscoveryError::Storage("Invalid discovery record path".to_string()))?;
    let mut prepared = std::ffi::OsString::from(".");
    prepared.push(file_name);
    prepared.push(".tmp");
    Ok(path.with_file_name(prepared))
}

#[cfg(unix)]
fn sync_discovery_directory(path: &Path) -> Result<(), DiscoveryError> {
    fs::File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(|e| DiscoveryError::Storage(e.to_string()))
}

#[cfg(not(unix))]
fn sync_discovery_directory(_path: &Path) -> Result<(), DiscoveryError> {
    Ok(())
}

fn remove_withdrawn_snapshot(path: &Path) -> Result<(), DiscoveryError> {
    match fs::remove_file(path) {
        Ok(()) => {
            let parent = path
                .parent()
                .ok_or_else(|| DiscoveryError::Storage("Invalid snapshot directory".to_string()))?;
            sync_discovery_directory(parent)
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(DiscoveryError::Storage(error.to_string())),
    }
}

fn persist_withdrawal(path: &Path, directory: &Path) -> Result<(), DiscoveryError> {
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(path)
        .and_then(|file| file.sync_all())
        .map_err(|error| DiscoveryError::Storage(error.to_string()))?;
    sync_discovery_directory(directory)
}

pub(super) fn subscription_uses_url(subscription: &StoredMobileSubscription, url: &str) -> bool {
    subscription.source_kind == "url"
        && subscription
            .subscription_url
            .as_deref()
            .is_some_and(|stored| normalized_url_eq(stored, url))
}

fn bundle_cross_binding_valid(bundle: &DiscoveryBundle) -> bool {
    let Some(ref manifest) = bundle.manifest else {
        return true;
    };
    let Some(ref sub) = bundle.subscription else {
        return false;
    };
    if sub.source_kind != "url" {
        return false;
    }
    let Some(sub_url) = sub.subscription_url.as_deref() else {
        return false;
    };
    if !normalized_url_eq(sub_url, &manifest.source_url) {
        return false;
    }
    let body_digest = subscription_digest(sub.content.as_bytes());
    if body_digest != manifest.raw_subscription_digest {
        return false;
    }
    bundle
        .subscription_digest
        .as_ref()
        .is_some_and(|d| d == &manifest.raw_subscription_digest)
}

fn manifest_matches_watermark(
    manifest: &StoredRelayManifest,
    watermark: &RevisionWatermark,
) -> bool {
    manifest.manifest.revision == watermark.highest_revision
        && subscription_digest(manifest.raw_manifest_json.as_bytes()) == watermark.manifest_sha256
}

fn bundle_matches_watermark(
    bundle: &DiscoveryBundle,
    digest: &Digest256,
    watermark: &DiscoveryWatermarks,
) -> bool {
    bundle.version == 1
        && bundle.seq == watermark.min_bundle_seq
        && watermark
            .bundle_sha256
            .as_ref()
            .is_none_or(|expected| expected == digest)
}

fn validate_incoming_against_state(
    prev_manifest: Option<&StoredRelayManifest>,
    watermarks: &DiscoveryWatermarks,
    sub: &StoredMobileSubscription,
    incoming: &StoredRelayManifest,
) -> Result<(), DiscoveryError> {
    if sub.source_kind != "url" {
        return Err(DiscoveryError::Storage(
            "Relay manifest requires URL subscription source".to_string(),
        ));
    }
    let Some(sub_url) = sub.subscription_url.as_deref() else {
        return Err(DiscoveryError::Storage(
            "Relay manifest missing matching subscription_url".to_string(),
        ));
    };
    if !normalized_url_eq(sub_url, &incoming.source_url) {
        return Err(DiscoveryError::Storage(
            "Relay manifest source_url does not match subscription source".to_string(),
        ));
    }
    let actual_digest = subscription_digest(sub.content.as_bytes());
    if actual_digest != incoming.raw_subscription_digest {
        return Err(DiscoveryError::Relay(
            RelayError::SubscriptionDigestMismatch,
        ));
    }
    let prev = prev_manifest
        .filter(|prev| normalized_url_eq(&prev.source_url, &incoming.source_url))
        .map(|prev| (prev.manifest.revision, prev.raw_manifest_json.as_bytes()));
    validate_revision_transition(
        prev,
        incoming.manifest.revision,
        incoming.raw_manifest_json.as_bytes(),
    )?;
    let url_key = canonical_url_hash(&incoming.source_url);
    if let Some(wm) = watermarks.sources.get(&url_key) {
        if incoming.manifest.revision < wm.highest_revision {
            return Err(DiscoveryError::Relay(RelayError::RevisionRollback {
                previous: wm.highest_revision,
                incoming: incoming.manifest.revision,
            }));
        }
        if incoming.manifest.revision == wm.highest_revision {
            let incoming_sha = subscription_digest(incoming.raw_manifest_json.as_bytes());
            if incoming_sha != wm.manifest_sha256 {
                return Err(DiscoveryError::Relay(RelayError::RevisionBytesMismatch {
                    revision: incoming.manifest.revision,
                }));
            }
        }
    }
    Ok(())
}

/// Atomically loads the sealed `(subscription, manifest, watermarks)` state under `MANIFEST_IO_LOCK`.
/// The authenticated watermark names the committed bundle, including a prepared bundle
/// whose final rename was interrupted. Legacy plaintext is accepted for fresh direct state.
pub fn load_discovery_state_at(
    bundle_path: &Path,
    watermark_path: &Path,
    legacy_sub_path: Option<&Path>,
    secret_box: &dyn RelaySecretBox,
) -> Result<LoadedDiscoveryState, DiscoveryError> {
    let withdrawn = MANIFEST_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut state =
        load_discovery_state_locked(bundle_path, watermark_path, legacy_sub_path, secret_box)?;
    if withdrawn.contains(bundle_path) {
        state.clear_active_snapshot();
    }
    Ok(state)
}

fn load_discovery_state_locked(
    bundle_path: &Path,
    watermark_path: &Path,
    legacy_sub_path: Option<&Path>,
    secret_box: &dyn RelaySecretBox,
) -> Result<LoadedDiscoveryState, DiscoveryError> {
    let withdrawal_marker = bundle_path.with_extension("revoked");
    let withdrawn = withdrawal_marker
        .try_exists()
        .map_err(|error| DiscoveryError::Storage(error.to_string()))?;
    let mut state = LoadedDiscoveryState {
        subscription: None,
        manifest: None,
        watermarks: DiscoveryWatermarks::default(),
        storage: DiscoveryStorage::Committed,
    };
    let watermark = read_sealed_json_file::<DiscoveryWatermarks>(watermark_path, secret_box)?
        .filter(|(wm, _)| wm.version == 1);
    if withdrawn {
        if let Some((watermarks, _)) = watermark {
            state.watermarks = watermarks;
        } else {
            state.storage = DiscoveryStorage::MissingHistory;
        }
        return Ok(state);
    }

    let canonical = read_sealed_json_file::<DiscoveryBundle>(bundle_path, secret_box)?;
    let Some((watermarks, _)) = watermark else {
        if canonical.is_some() || bundle_path.exists() || watermark_path.exists() {
            state.storage = DiscoveryStorage::MissingHistory;
            state.subscription = canonical
                .filter(|(bundle, _)| bundle.version == 1)
                .and_then(|(bundle, _)| bundle.subscription);
        } else if let Some(path) = legacy_sub_path {
            state.subscription = persistence::read_subscription_file(path).ok().flatten();
        }
        return Ok(state);
    };

    let matches = |(bundle, digest): &(DiscoveryBundle, Digest256)| {
        bundle_matches_watermark(bundle, digest, &watermarks)
    };
    let committed = match canonical.filter(matches) {
        Some(record) => Some(record),
        None => {
            let prepared = prepared_path(bundle_path)?;
            let record =
                read_sealed_json_file::<DiscoveryBundle>(&prepared, secret_box)?.filter(matches);
            if record.is_some() {
                state.storage = DiscoveryStorage::Prepared;
            }
            record
        }
    };
    if let Some((mut bundle, _)) = committed {
        if bundle_cross_binding_valid(&bundle) {
            state.manifest = bundle.manifest.take().filter(|manifest| {
                watermarks
                    .sources
                    .get(&canonical_url_hash(&manifest.source_url))
                    .is_some_and(|wm| manifest_matches_watermark(manifest, wm))
            });
        }
        state.subscription = bundle.subscription;
    }
    state.watermarks = watermarks;
    Ok(state)
}

/// Atomically commits `(subscription, manifest, watermarks)` into Keystore-sealed storage in a
/// single logical transaction. Renaming the watermark commits a synced prepared bundle.
/// The final bundle rename is recoverable from disk if interrupted.
pub fn commit_discovery_transaction_at(
    bundle_path: &Path,
    watermark_path: &Path,
    legacy_sub_path: Option<&Path>,
    secret_box: &dyn RelaySecretBox,
    tx: DiscoveryTransaction<'_>,
    now_unix: i64,
) -> Result<LoadedDiscoveryState, DiscoveryError> {
    let mut withdrawn = MANIFEST_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let bundle_tmp = prepared_path(bundle_path)?;
    let wm_tmp = prepared_path(watermark_path)?;
    let withdrawal_marker = bundle_path.with_extension("revoked");
    let parent = bundle_path
        .parent()
        .ok_or_else(|| DiscoveryError::Storage("Invalid relay bundle path".to_string()))?;
    let current =
        load_discovery_state_locked(bundle_path, watermark_path, legacy_sub_path, secret_box);
    if let DiscoveryTransaction::RevokeActiveManifest { source_url } = &tx {
        if let Ok(other) = &current {
            if other
                .subscription
                .as_ref()
                .is_some_and(|subscription| !subscription_uses_url(subscription, source_url))
            {
                let mut state = other.clone();
                if withdrawn.contains(bundle_path) {
                    state.clear_active_snapshot();
                }
                return Ok(state);
            }
        }

        withdrawn.insert(bundle_path.to_path_buf());
        let fresh_history = current.as_ref().is_ok_and(|state| {
            state.storage != DiscoveryStorage::MissingHistory
                && state.watermarks.min_bundle_seq == 0
        });
        if !fresh_history && persist_withdrawal(&withdrawal_marker, parent).is_err() {
            log::warn!("[fracture] could not persist the subscription withdrawal marker");
        }
        // Withdraw the old ciphertext independently of Keystore sealing and of the watermark
        // transaction. The retained watermark keeps the revision floor after a failed write.
        for path in [
            Some(bundle_path),
            Some(bundle_tmp.as_path()),
            legacy_sub_path,
        ]
        .into_iter()
        .flatten()
        {
            if remove_withdrawn_snapshot(path).is_err() {
                log::warn!("[fracture] failed to remove a withdrawn subscription snapshot");
            }
        }
    }
    let mut current = current?;
    if withdrawn.contains(bundle_path) {
        current.clear_active_snapshot();
    }

    let wm_parent = watermark_path
        .parent()
        .ok_or_else(|| DiscoveryError::Storage("Invalid relay watermark path".to_string()))?;
    fs::create_dir_all(parent).map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    if wm_parent != parent {
        fs::create_dir_all(wm_parent).map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    }

    if current.storage == DiscoveryStorage::MissingHistory {
        return Err(DiscoveryError::Storage(
            "Previously committed discovery history is unavailable".to_string(),
        ));
    }
    let mut next_watermarks = current.watermarks.clone();
    let effective_clock = now_unix.max(next_watermarks.highest_clock_unix);
    let next_seq = next_watermarks
        .min_bundle_seq
        .checked_add(1)
        .ok_or_else(|| DiscoveryError::Storage("Discovery sequence exhausted".to_string()))?;

    let (next_sub, next_manifest, next_digest) = match tx {
        DiscoveryTransaction::SaveSubscription {
            subscription,
            manifest,
        } => {
            if let Some(incoming) = manifest {
                validate_incoming_against_state(
                    current.manifest.as_ref(),
                    &next_watermarks,
                    subscription,
                    incoming,
                )?;
                let url_key = canonical_url_hash(&incoming.source_url);
                let manifest_sha = subscription_digest(incoming.raw_manifest_json.as_bytes());
                let updated_at = effective_clock.max(incoming.updated_at_unix);
                next_watermarks.sources.insert(
                    url_key,
                    RevisionWatermark {
                        highest_revision: incoming.manifest.revision,
                        manifest_sha256: manifest_sha,
                        updated_at_unix: updated_at,
                    },
                );
            }
            let digest = subscription_digest(subscription.content.as_bytes());
            (Some(subscription.clone()), manifest.cloned(), Some(digest))
        }
        DiscoveryTransaction::RevokeActiveManifest { .. } | DiscoveryTransaction::DeleteAll => {
            // Withdrawals and deletes both retain the revision floors.
            (None, None, None)
        }
    };

    next_watermarks.version = 1;
    next_watermarks.min_bundle_seq = next_seq;
    next_watermarks.highest_clock_unix = effective_clock;

    let next_bundle = DiscoveryBundle {
        version: 1,
        seq: next_seq,
        subscription: next_sub.clone(),
        manifest: next_manifest.clone(),
        subscription_digest: next_digest,
    };

    if current.storage == DiscoveryStorage::Prepared && !withdrawn.contains(bundle_path) {
        // Preserve the last commit before reusing its prepared path.
        fs::rename(&bundle_tmp, bundle_path).map_err(|e| DiscoveryError::Storage(e.to_string()))?;
        sync_discovery_directory(parent)?;
    }

    let mut stage = || {
        let digest = write_sealed_temp_file(&bundle_tmp, &next_bundle, secret_box)?;
        sync_discovery_directory(parent)?;
        next_watermarks.bundle_sha256 = Some(digest);
        write_sealed_temp_file(&wm_tmp, &next_watermarks, secret_box)?;
        fs::rename(&wm_tmp, watermark_path).map_err(|e| DiscoveryError::Storage(e.to_string()))
    };
    if let Err(err) = stage() {
        let _ = fs::remove_file(&bundle_tmp);
        let _ = fs::remove_file(&wm_tmp);
        return Err(err);
    }
    sync_discovery_directory(wm_parent)?;
    let storage = if fs::rename(&bundle_tmp, bundle_path).is_ok() {
        DiscoveryStorage::Committed
    } else {
        DiscoveryStorage::Prepared
    };

    if let Some(legacy_path) = legacy_sub_path {
        if legacy_path.exists() {
            let _ = fs::remove_file(legacy_path);
        }
    }
    remove_withdrawn_snapshot(&withdrawal_marker)?;
    withdrawn.remove(bundle_path);

    Ok(LoadedDiscoveryState {
        subscription: next_sub,
        manifest: next_manifest,
        watermarks: next_watermarks,
        storage,
    })
}

/// Writes `stored` encrypted via Android Keystore (`AES/GCM/NoPadding`), atomically with `0600`.
/// Plaintext provider secrets and `source_url` are never written to disk.
pub fn write_relay_manifest_file(
    path: &Path,
    stored: &StoredRelayManifest,
    secret_box: &dyn RelaySecretBox,
) -> Result<(), DiscoveryError> {
    let _guard = MANIFEST_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let parent = path
        .parent()
        .ok_or_else(|| DiscoveryError::Storage("Invalid relay manifest path".to_string()))?;
    fs::create_dir_all(parent).map_err(|e| DiscoveryError::Storage(e.to_string()))?;

    let plaintext =
        serde_json::to_string(stored).map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    let sealed = secret_box
        .seal(&plaintext)
        .map_err(DiscoveryError::Storage)?;
    if !sealed.is_valid_format() {
        return Err(DiscoveryError::Storage(
            "Invalid sealed manifest envelope format".to_string(),
        ));
    }
    let sealed_json =
        serde_json::to_string(&sealed).map_err(|e| DiscoveryError::Storage(e.to_string()))?;

    let file_name = path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("relay-manifest.json");
    let temp_path = parent.join(format!(".{file_name}.tmp"));

    {
        let mut options = fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options
            .open(&temp_path)
            .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))
                .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
        }
        file.write_all(sealed_json.as_bytes())
            .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
        file.sync_all()
            .map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    }

    fs::rename(&temp_path, path).map_err(|e| DiscoveryError::Storage(e.to_string()))
}

/// Reads and decrypts a sealed relay manifest.
///
/// Fail-closed behavior: if the file contains legacy plaintext, malformed JSON, tampered
/// ciphertext, or the Keystore key was lost/invalidated, removes the unusable file without
/// recovering plaintext and returns `Ok(None)` so runtime falls back to Direct.
pub fn read_relay_manifest_file(
    path: &Path,
    secret_box: &dyn RelaySecretBox,
) -> Result<Option<StoredRelayManifest>, DiscoveryError> {
    let _guard = MANIFEST_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !path.exists() {
        return Ok(None);
    }
    let contents = fs::read_to_string(path).map_err(|e| DiscoveryError::Storage(e.to_string()))?;
    let Ok(envelope) = serde_json::from_str::<SealedManifestEnvelope>(&contents) else {
        let _ = fs::remove_file(path);
        return Ok(None);
    };
    if !envelope.is_valid_format() {
        let _ = fs::remove_file(path);
        return Ok(None);
    }
    let Ok(plaintext_json) = secret_box.unseal(&envelope) else {
        let _ = fs::remove_file(path);
        return Ok(None);
    };
    let Ok(stored) = serde_json::from_str::<StoredRelayManifest>(&plaintext_json) else {
        let _ = fs::remove_file(path);
        return Ok(None);
    };
    Ok(Some(stored))
}

pub fn remove_relay_manifest_file(path: &Path) -> Result<(), DiscoveryError> {
    let _guard = MANIFEST_IO_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if !path.exists() {
        return Ok(());
    }
    fs::remove_file(path).map_err(|e| DiscoveryError::Storage(e.to_string()))
}

#[cfg(target_os = "android")]
pub(super) fn load_recovery_state_at(
    data_dir: &Path,
    secret_box: &dyn RelaySecretBox,
) -> Result<LoadedDiscoveryState, DiscoveryError> {
    load_discovery_state_at(
        &data_dir.join(RELAY_MANIFEST_REL_PATH),
        &data_dir.join(RELAY_WATERMARK_REL_PATH),
        None,
        secret_box,
    )
}

pub fn load_discovery_state(app: &AppHandle) -> Result<LoadedDiscoveryState, String> {
    let bundle_path = manifest_file_path(app)?;
    let watermark_path = watermark_file_path(app)?;
    let legacy_path = persistence::subscription_file_path(app).ok();
    let secret_box = AppRelaySecretBox::new(app);
    load_discovery_state_at(
        &bundle_path,
        &watermark_path,
        legacy_path.as_deref(),
        &secret_box,
    )
    .map_err(|e| e.to_string())
}

pub fn commit_discovery_transaction(
    app: &AppHandle,
    tx: DiscoveryTransaction<'_>,
    now_unix: i64,
) -> Result<LoadedDiscoveryState, String> {
    let bundle_path = manifest_file_path(app)?;
    let watermark_path = watermark_file_path(app)?;
    let legacy_path = persistence::subscription_file_path(app).ok();
    let secret_box = AppRelaySecretBox::new(app);
    commit_discovery_transaction_at(
        &bundle_path,
        &watermark_path,
        legacy_path.as_deref(),
        &secret_box,
        tx,
        now_unix,
    )
    .map_err(|e| e.to_string())
}

pub fn load_subscription(app: &AppHandle) -> Result<Option<StoredMobileSubscription>, String> {
    Ok(load_discovery_state(app)?.subscription)
}

pub fn save_relay_manifest(app: &AppHandle, stored: &StoredRelayManifest) -> Result<(), String> {
    let state = load_discovery_state(app)?;
    if let Some(sub) = state.subscription {
        let now = stored
            .updated_at_unix
            .max(state.watermarks.highest_clock_unix);
        commit_discovery_transaction(
            app,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub,
                manifest: Some(stored),
            },
            now,
        )?;
        return Ok(());
    }
    let path = manifest_file_path(app)?;
    let secret_box = AppRelaySecretBox::new(app);
    write_relay_manifest_file(&path, stored, &secret_box).map_err(|e| e.to_string())
}

pub fn load_relay_manifest(app: &AppHandle) -> Result<Option<StoredRelayManifest>, String> {
    Ok(load_discovery_state(app)?.manifest)
}

/// Loads the persisted manifest only if it is unexpired and the clock has not rolled back.
pub fn load_usable_relay_manifest(
    app: &AppHandle,
    now_unix: i64,
) -> Result<Option<StoredRelayManifest>, String> {
    let state = load_discovery_state(app)?;
    Ok(state.usable_manifest_at(now_unix).cloned())
}

pub fn clear_relay_manifest(app: &AppHandle) -> Result<(), String> {
    let state = load_discovery_state(app)?;
    if let Some(sub) = state.subscription {
        commit_discovery_transaction(
            app,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub,
                manifest: None,
            },
            state.watermarks.highest_clock_unix,
        )?;
        return Ok(());
    }
    let path = manifest_file_path(app)?;
    remove_relay_manifest_file(&path).map_err(|e| e.to_string())
}

/// Normalizes two subscription URLs for equality (scheme/host case-insensitivity, default ports).
#[must_use]
pub fn normalized_url_eq(left: &str, right: &str) -> bool {
    let left = left.trim();
    let right = right.trim();
    match (Url::parse(left), Url::parse(right)) {
        (Ok(a), Ok(b)) => a == b,
        _ => left == right,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::relay::{parse_manifest_v1, subscription_digest};

    #[test]
    fn cached_manifest_requires_local_time_at_watermark() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../crates/proxy-core/tests/relay/fixture_v1.json"
        ))
        .unwrap();
        let now = fixture["now_unix"].as_i64().unwrap();
        let raw = fixture["manifest_v1"].to_string();
        let manifest = parse_manifest_v1(raw.as_bytes()).unwrap().manifest;
        let state = LoadedDiscoveryState {
            subscription: None,
            manifest: Some(StoredRelayManifest {
                source_url: "https://sub.example.invalid/a".into(),
                origin: "https://sub.example.invalid".into(),
                raw_manifest_json: raw,
                raw_subscription_digest: manifest.subscription_digest.clone(),
                manifest,
                updated_at_unix: now,
            }),
            watermarks: DiscoveryWatermarks {
                highest_clock_unix: now + 5,
                ..Default::default()
            },
            storage: DiscoveryStorage::Committed,
        };

        assert!(state.usable_manifest_at(now + 4).is_none());
        assert!(state.usable_manifest_at(now + 5).is_some());
    }

    #[test]
    fn relay_manifest_persists_with_0600_redacts_secrets_and_clears() {
        let fixture: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../crates/proxy-core/tests/relay/fixture_v1.json"
        ))
        .expect("fixture parses");
        let raw_body = fixture["raw_subscription_body"]
            .as_str()
            .unwrap()
            .as_bytes();
        let sub_digest = subscription_digest(raw_body);
        assert_eq!(
            sub_digest.as_str(),
            fixture["subscription_digest"].as_str().unwrap()
        );

        let manifest_json = serde_json::to_string(&fixture["manifest_v1"]).unwrap();
        let parsed = parse_manifest_v1(manifest_json.as_bytes()).expect("fixture manifest parses");
        let now = fixture["now_unix"].as_i64().unwrap();

        let stored = StoredRelayManifest {
            source_url: fixture["subscription_url"].as_str().unwrap().to_string(),
            origin: "https://sub.example.invalid".to_string(),
            raw_manifest_json: manifest_json,
            raw_subscription_digest: sub_digest,
            manifest: parsed.manifest,
            updated_at_unix: now,
        };
        assert!(stored.is_valid_at(now));
        assert!(!stored.is_valid_at(stored.manifest.expires_at));

        let expected_binding_id = fixture["manifest_v1"]["profiles"][0]["transports"][0]
            ["binding_id"]
            .as_str()
            .expect("fixture binding_id");
        let summary_json = serde_json::to_string(&stored.summary()).expect("serialize summary");
        assert!(summary_json.contains(expected_binding_id));
        assert!(summary_json.contains("vk_turn"));
        for secret in [
            fixture["manifest_v1"]["profiles"][0]["transports"][0]["parameters"]["turnable_client"]
                ["call_id"]
                .as_str(),
            fixture["manifest_v1"]["profiles"][0]["transports"][0]["parameters"]["turnable_client"]
                ["user_uuid"]
                .as_str(),
            fixture["manifest_v1"]["profiles"][0]["transports"][0]["parameters"]["turnable_client"]
                ["pub_key"]
                .as_str(),
            fixture["manifest_v1"]["profiles"][0]["transports"][1]["parameters"]["room_uri"]
                .as_str(),
            fixture["manifest_v1"]["profiles"][0]["transports"][1]["parameters"]["client_key_pem"]
                .as_str(),
        ]
        .into_iter()
        .flatten()
        {
            assert!(
                !summary_json.contains(secret),
                "summary unexpectedly leaked secret"
            );
        }

        struct TestSecretBox {
            key_available: std::sync::atomic::AtomicBool,
            reject_seal: std::sync::atomic::AtomicBool,
        }
        impl TestSecretBox {
            fn xor_cipher(data: &[u8], salt: u8) -> Vec<u8> {
                data.iter()
                    .enumerate()
                    .map(|(i, b)| b ^ salt ^ (i as u8))
                    .collect()
            }
        }
        impl RelaySecretBox for TestSecretBox {
            fn seal(&self, plaintext_json: &str) -> Result<SealedManifestEnvelope, String> {
                if !self.key_available.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err("Key missing".to_string());
                }
                if self.reject_seal.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err("Sealing temporarily unavailable".to_string());
                }
                let ct = Self::xor_cipher(plaintext_json.as_bytes(), 0x5A);
                let hex: String = ct.iter().map(|b| format!("{b:02x}")).collect();
                Ok(SealedManifestEnvelope {
                    format: keystore::SEALED_FORMAT_V1.to_string(),
                    iv_b64: uuid::Uuid::new_v4().simple().to_string(),
                    ciphertext_b64: hex,
                })
            }

            fn unseal(&self, envelope: &SealedManifestEnvelope) -> Result<String, String> {
                if !self.key_available.load(std::sync::atomic::Ordering::SeqCst) {
                    return Err("Key missing".to_string());
                }
                if envelope.format != keystore::SEALED_FORMAT_V1 {
                    return Err("Unsupported format".to_string());
                }
                let mut bytes = Vec::with_capacity(envelope.ciphertext_b64.len() / 2);
                let hex_bytes = envelope.ciphertext_b64.as_bytes();
                if !hex_bytes.len().is_multiple_of(2) {
                    return Err("Corrupt ciphertext".to_string());
                }
                for pair in hex_bytes.as_chunks::<2>().0 {
                    let s = std::str::from_utf8(pair).map_err(|_| "Bad hex")?;
                    bytes.push(u8::from_str_radix(s, 16).map_err(|_| "Bad hex byte")?);
                }
                let plain = Self::xor_cipher(&bytes, 0x5A);
                String::from_utf8(plain).map_err(|e| e.to_string())
            }
        }

        let secret_box = TestSecretBox {
            key_available: std::sync::atomic::AtomicBool::new(true),
            reject_seal: std::sync::atomic::AtomicBool::new(false),
        };
        let dir =
            std::env::temp_dir().join(format!("fracture-relay-store-{}", uuid::Uuid::new_v4()));
        let path = dir.join("relay-manifest.json");
        write_relay_manifest_file(&path, &stored, &secret_box).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }

        let on_disk = fs::read_to_string(&path).unwrap();
        assert!(on_disk.contains(keystore::SEALED_FORMAT_V1));
        assert!(
            !on_disk.contains(&stored.source_url),
            "source_url must not appear on disk"
        );
        assert!(
            !on_disk.contains(expected_binding_id),
            "binding plaintext leaked on disk"
        );

        let loaded = read_relay_manifest_file(&path, &secret_box)
            .unwrap()
            .unwrap();
        assert_eq!(loaded, stored);

        // Key loss fails closed, clears stale file, and never restores plaintext.
        secret_box
            .key_available
            .store(false, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(read_relay_manifest_file(&path, &secret_box).unwrap(), None);
        assert!(!path.exists(), "unreadable keystore blob must be removed");

        // Legacy plaintext JSON also fails closed and is wiped.
        fs::write(&path, serde_json::to_string(&stored).unwrap()).unwrap();
        secret_box
            .key_available
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(read_relay_manifest_file(&path, &secret_box).unwrap(), None);
        assert!(!path.exists(), "legacy plaintext file must be wiped");

        remove_relay_manifest_file(&path).unwrap();
        assert!(!path.exists());

        // Atomic unified bundle + watermark tests (Commit 1 regressions).
        let sub_a = StoredMobileSubscription {
            content: fixture["raw_subscription_body"]
                .as_str()
                .unwrap()
                .to_string(),
            port: 12_334,
            preview: crate::mobile::AndroidConfigPreview {
                inbound_tag: "tun".to_string(),
                inbound_protocol: "tun".to_string(),
                profile_count: 1,
                skipped_errors: Vec::new(),
                capabilities: Default::default(),
                selected_profile_tag: None,
                profile_selection_notice: None,
            },
            source_kind: "url".to_string(),
            subscription_url: Some("https://sub.example.invalid/a".to_string()),
            selected_profile_tag: None,
        };
        let mut sub_b = sub_a.clone();
        sub_b.subscription_url = Some("https://sub.example.invalid/b".to_string());
        let manifest_a = StoredRelayManifest {
            source_url: "https://sub.example.invalid/a".to_string(),
            origin: "https://sub.example.invalid".to_string(),
            raw_manifest_json: stored.raw_manifest_json.clone(),
            raw_subscription_digest: stored.raw_subscription_digest.clone(),
            manifest: stored.manifest.clone(),
            updated_at_unix: now,
        };
        let mut manifest_b = manifest_a.clone();
        manifest_b.source_url = "https://sub.example.invalid/b".to_string();
        manifest_b.raw_manifest_json = manifest_b
            .raw_manifest_json
            .replace("\"revision\":", "\"revision\": ");

        let bundle_path = dir.join("relay-manifest.json");
        let wm_path = dir.join("relay-watermark.json");
        let legacy_path = dir.join("subscription.json");
        fs::write(&legacy_path, "{\"legacy\":true}").unwrap();

        let state1 = commit_discovery_transaction_at(
            &bundle_path,
            &wm_path,
            Some(&legacy_path),
            &secret_box,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub_a,
                manifest: Some(&manifest_a),
            },
            now,
        )
        .unwrap();
        assert!(
            !legacy_path.exists(),
            "plaintext legacy subscription cleaned after sealed commit"
        );
        let on_disk_bundle = fs::read_to_string(&bundle_path).unwrap();
        assert!(
            !on_disk_bundle.contains("sub.example.invalid/a"),
            "bundle must seal source_url"
        );
        let rev5_snapshot = fs::read(&bundle_path).unwrap();
        assert_eq!(state1.watermarks.min_bundle_seq, 1);

        // Fault injection on bundle temp file preserves both A's source/body AND A's manifest.
        let blocking_tmp = dir.join(".relay-manifest.json.tmp");
        fs::create_dir_all(&blocking_tmp).unwrap();
        assert!(commit_discovery_transaction_at(
            &bundle_path,
            &wm_path,
            Some(&legacy_path),
            &secret_box,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub_b,
                manifest: Some(&manifest_b),
            },
            now + 5,
        )
        .is_err());
        fs::remove_dir_all(&blocking_tmp).unwrap();
        let after_fault =
            load_discovery_state_at(&bundle_path, &wm_path, Some(&legacy_path), &secret_box)
                .unwrap();
        assert_eq!(
            after_fault
                .subscription
                .as_ref()
                .unwrap()
                .subscription_url
                .as_deref(),
            Some("https://sub.example.invalid/a")
        );
        assert_eq!(
            after_fault.manifest.as_ref().unwrap().source_url,
            "https://sub.example.invalid/a"
        );

        // Advance URL A to higher revision, then downgrade to DirectOnly, Revoke, and Delete:
        // watermark survives all clears and blocks lower revisions AND rolled-back ciphertext.
        let mut manifest_a_rev_high = manifest_a.clone();
        manifest_a_rev_high.manifest.revision += 2;
        manifest_a_rev_high.raw_manifest_json =
            serde_json::to_string(&manifest_a_rev_high.manifest).unwrap();
        let previous_watermark = fs::read(&wm_path).unwrap();
        commit_discovery_transaction_at(
            &bundle_path,
            &wm_path,
            Some(&legacy_path),
            &secret_box,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub_a,
                manifest: Some(&manifest_a_rev_high),
            },
            now + 10,
        )
        .unwrap();

        // Rewind the renames to either side of the watermark commit point.
        let committed_watermark = fs::read(&wm_path).unwrap();
        fs::rename(&bundle_path, &blocking_tmp).unwrap();
        fs::write(&bundle_path, &rev5_snapshot).unwrap();
        fs::write(&wm_path, &previous_watermark).unwrap();
        let before_commit =
            load_discovery_state_at(&bundle_path, &wm_path, Some(&legacy_path), &secret_box)
                .unwrap();
        assert_eq!(
            before_commit.manifest.unwrap().manifest.revision,
            manifest_a.manifest.revision
        );
        fs::write(&wm_path, &committed_watermark).unwrap();
        let after_commit =
            load_discovery_state_at(&bundle_path, &wm_path, Some(&legacy_path), &secret_box)
                .unwrap();
        assert_eq!(
            after_commit.manifest.unwrap().manifest.revision,
            manifest_a_rev_high.manifest.revision
        );
        assert_eq!(after_commit.subscription.unwrap().content, sub_a.content);

        // A failed next transaction must preserve a commit recovered from the prepared path.
        let blocking_watermark = dir.join(".relay-watermark.json.tmp");
        fs::create_dir(&blocking_watermark).unwrap();
        let failed_next = commit_discovery_transaction_at(
            &bundle_path,
            &wm_path,
            Some(&legacy_path),
            &secret_box,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub_b,
                manifest: Some(&manifest_b),
            },
            now + 15,
        );
        assert!(matches!(failed_next, Err(DiscoveryError::Storage(_))));
        fs::remove_dir(&blocking_watermark).unwrap();
        let still_committed =
            load_discovery_state_at(&bundle_path, &wm_path, Some(&legacy_path), &secret_box)
                .unwrap();
        assert_eq!(
            still_committed.manifest.unwrap().manifest.revision,
            manifest_a_rev_high.manifest.revision
        );

        // DirectOnly clear keeps watermark revision.
        commit_discovery_transaction_at(
            &bundle_path,
            &wm_path,
            Some(&legacy_path),
            &secret_box,
            DiscoveryTransaction::SaveSubscription {
                subscription: &sub_a,
                manifest: None,
            },
            now + 20,
        )
        .unwrap();
        // Lower revision (manifest_a = prev rev) must still be rejected against watermark!
        assert!(matches!(
            commit_discovery_transaction_at(
                &bundle_path,
                &wm_path,
                Some(&legacy_path),
                &secret_box,
                DiscoveryTransaction::SaveSubscription {
                    subscription: &sub_a,
                    manifest: Some(&manifest_a),
                },
                now + 25,
            ),
            Err(DiscoveryError::Relay(RelayError::RevisionRollback { .. }))
        ));
        // Swapping older valid sealed copy back onto disk fails closed against `min_bundle_seq`.
        fs::write(&bundle_path, &rev5_snapshot).unwrap();
        let rolled_back =
            load_discovery_state_at(&bundle_path, &wm_path, Some(&legacy_path), &secret_box)
                .unwrap();
        assert!(rolled_back.subscription.is_none());
        assert!(rolled_back.manifest.is_none());
        assert!(rolled_back.watermarks.min_bundle_seq >= 3);

        // Corruption or removal of the history must not turn the old ciphertext into a new baseline.
        for corrupt in [true, false] {
            if corrupt {
                fs::write(&wm_path, b"invalid sealed record").unwrap();
            } else {
                fs::remove_file(&wm_path).unwrap();
            }
            let degraded =
                load_discovery_state_at(&bundle_path, &wm_path, Some(&legacy_path), &secret_box)
                    .unwrap();
            assert!(degraded.manifest.is_none());
            assert_eq!(degraded.subscription.unwrap().content, sub_a.content);
            assert!(matches!(
                commit_discovery_transaction_at(
                    &bundle_path,
                    &wm_path,
                    Some(&legacy_path),
                    &secret_box,
                    DiscoveryTransaction::SaveSubscription {
                        subscription: &sub_a,
                        manifest: Some(&manifest_a),
                    },
                    now + 30,
                ),
                Err(DiscoveryError::Storage(_))
            ));
        }

        let revoked_bundle = dir.join("revocation").join("relay-manifest.json");
        let revoked_watermark = revoked_bundle.with_file_name("relay-watermark.json");
        let transact = |tx| {
            commit_discovery_transaction_at(
                &revoked_bundle,
                &revoked_watermark,
                None,
                &secret_box,
                tx,
                now + 30,
            )
        };
        transact(DiscoveryTransaction::SaveSubscription {
            subscription: &sub_a,
            manifest: Some(&manifest_a_rev_high),
        })
        .unwrap();

        let unrelated = transact(DiscoveryTransaction::RevokeActiveManifest {
            source_url: &manifest_b.source_url,
        })
        .unwrap();
        assert_eq!(
            unrelated.manifest.unwrap().source_url,
            manifest_a_rev_high.source_url
        );
        let stale_record = fs::read(&revoked_bundle).unwrap();

        secret_box
            .reject_seal
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let revoked = transact(DiscoveryTransaction::RevokeActiveManifest {
            source_url: &manifest_a.source_url,
        });
        // Read the files without the in-process state to simulate a restart.
        let restarted =
            load_discovery_state_locked(&revoked_bundle, &revoked_watermark, None, &secret_box)
                .unwrap();

        assert!(matches!(revoked, Err(DiscoveryError::Storage(_))));
        assert!(restarted.subscription.is_none());
        assert!(restarted.manifest.is_none());
        assert_eq!(
            restarted.watermarks.sources[&canonical_url_hash(&manifest_a.source_url)]
                .highest_revision,
            manifest_a_rev_high.manifest.revision
        );

        fs::write(&revoked_bundle, &stale_record).unwrap();
        let replayed =
            load_discovery_state_locked(&revoked_bundle, &revoked_watermark, None, &secret_box)
                .unwrap();
        assert!(replayed.subscription.is_none());
        assert!(replayed.manifest.is_none());

        secret_box
            .reject_seal
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let rollback = transact(DiscoveryTransaction::SaveSubscription {
            subscription: &sub_a,
            manifest: Some(&manifest_a),
        });
        assert!(matches!(
            rollback,
            Err(DiscoveryError::Relay(RelayError::RevisionRollback { .. }))
        ));
        transact(DiscoveryTransaction::SaveSubscription {
            subscription: &sub_a,
            manifest: Some(&manifest_a_rev_high),
        })
        .unwrap();
        let reauthorized =
            load_discovery_state_at(&revoked_bundle, &revoked_watermark, None, &secret_box)
                .unwrap();
        assert_eq!(
            reauthorized.manifest.unwrap().manifest.revision,
            manifest_a_rev_high.manifest.revision
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
