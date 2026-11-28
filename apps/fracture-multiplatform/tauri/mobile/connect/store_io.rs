//! Overlay store file in the app data dir (canon.connect-carousel C6).
//!
//! Same directory and atomic tmp+rename writer as the other mobile-foundation
//! files. The schema, LRU and identity hashing live in `proxy-core`.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use proxy_core::consts::service::OVERLAY_STORE_FILE_NAME;
use proxy_core::xray::connect::{OverlayStore, OverlayStoreError};
use tauri::{path::BaseDirectory, AppHandle, Manager};

use super::orchestrator::OverlayStoreIo;
use crate::mobile::persistence::atomic_write;

const OVERLAY_STORE_DIR: &str = "mobile-foundation";

/// Process-wide "do not overwrite the store file" marker (shared by every store handle).
pub type ReadOnlyFlag = Arc<AtomicBool>;

/// Overlay store backed by one JSON file.
///
/// A file written by a newer app (`UnsupportedVersion`) loads as empty but is never
/// overwritten: the store turns read-only for the rest of the process run (amend1 R7).
pub struct FileOverlayStore {
    path: PathBuf,
    read_only: ReadOnlyFlag,
}

impl FileOverlayStore {
    pub fn new(path: PathBuf, read_only: ReadOnlyFlag) -> Self {
        Self { path, read_only }
    }

    pub fn for_app(app: &AppHandle, read_only: ReadOnlyFlag) -> Result<Self, String> {
        app.path()
            .resolve(
                format!("{OVERLAY_STORE_DIR}/{OVERLAY_STORE_FILE_NAME}"),
                BaseDirectory::AppData,
            )
            .map(|path| Self::new(path, read_only))
            .map_err(|error| format!("Failed to resolve overlay store path: {error}"))
    }
}

impl OverlayStoreIo for FileOverlayStore {
    /// Missing or unreadable file = empty store: the carousel simply runs in full.
    fn load(&self) -> OverlayStore {
        let json = match fs::read_to_string(&self.path) {
            Ok(json) => json,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return OverlayStore::default()
            }
            Err(error) => {
                log::warn!("[fracture] overlay store unreadable: {error}");
                return OverlayStore::default();
            }
        };
        match OverlayStore::from_json(&json) {
            Ok(store) => store,
            Err(error @ OverlayStoreError::UnsupportedVersion { .. }) => {
                // Keep the newer file intact; warn once per process run.
                if !self.read_only.swap(true, Ordering::SeqCst) {
                    log::warn!("[fracture] overlay store kept read-only: {error}");
                }
                OverlayStore::from_json_or_empty(&json)
            }
            Err(error) => {
                log::warn!("[fracture] overlay store invalid: {error}");
                OverlayStore::default()
            }
        }
    }

    fn save(&self, store: &OverlayStore) -> Result<(), String> {
        if self.read_only.load(Ordering::SeqCst) {
            return Ok(());
        }
        let json = store.to_json_pretty().map_err(|e| e.user_message)?;
        atomic_write(&self.path, &json)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::xray::connect::{ConnectOverlay, ProfileIdentity, UtlsFingerprint};

    fn temp_store() -> (FileOverlayStore, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("fracture-overlay-store-{}", uuid::Uuid::new_v4()));
        (
            FileOverlayStore::new(dir.join(OVERLAY_STORE_FILE_NAME), ReadOnlyFlag::default()),
            dir,
        )
    }

    fn identity() -> ProfileIdentity {
        ProfileIdentity::from_parts(
            "203.0.113.9",
            443,
            "user-id",
            "reality",
            "sni.example",
            "xhttp",
            "/p",
        )
    }

    #[test]
    fn missing_file_loads_empty_store() {
        let (store, _dir) = temp_store();
        assert_eq!(store.load(), OverlayStore::default());
    }

    #[test]
    fn save_then_load_roundtrips_without_raw_secrets() {
        let (store, dir) = temp_store();
        let mut data = OverlayStore::default();
        let overlay = ConnectOverlay {
            fingerprint: Some(UtlsFingerprint::Firefox),
            hello_fragment: true,
            ..Default::default()
        };
        data.upsert_ok(identity(), overlay, 1_700_000_000);
        store.save(&data).expect("save");

        assert_eq!(store.load(), data);
        let raw = fs::read_to_string(&store.path).expect("read raw");
        for secret in ["203.0.113.9", "user-id", "sni.example"] {
            assert!(!raw.contains(secret), "store file leaked {secret}");
        }
        assert!(!dir.join(format!(".{OVERLAY_STORE_FILE_NAME}.tmp")).exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_loads_empty_store() {
        let (store, dir) = temp_store();
        fs::create_dir_all(&dir).expect("dir");
        fs::write(&store.path, "{ not json").expect("write");
        assert_eq!(store.load(), OverlayStore::default());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unsupported_version_file_is_never_overwritten() {
        let (store, dir) = temp_store();
        fs::create_dir_all(&dir).expect("dir");
        let newer = r#"{"version":99,"entries":[],"future_field":true}"#;
        fs::write(&store.path, newer).expect("write");

        // A connect: load (empty), learn a winner, persist.
        let mut loaded = store.load();
        assert_eq!(loaded, OverlayStore::default());
        loaded.upsert_ok(identity(), ConnectOverlay::default(), 1_700_000_000);
        store.save(&loaded).expect("save is a silent no-op");

        assert_eq!(fs::read_to_string(&store.path).expect("read"), newer);
        assert!(store.read_only.load(Ordering::SeqCst));
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn corrupt_file_is_replaced_on_save() {
        let (store, dir) = temp_store();
        fs::create_dir_all(&dir).expect("dir");
        fs::write(&store.path, "{ not json").expect("write");
        let mut loaded = store.load();
        loaded.upsert_ok(identity(), ConnectOverlay::default(), 1);
        store.save(&loaded).expect("save");
        assert_eq!(store.load(), loaded);
        let _ = fs::remove_dir_all(dir);
    }
}
