//! Persisted overlay store (pure; I/O is the caller's). canon.connect-carousel C6.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use super::overlay::{ConnectOverlay, ProfileIdentity};
use crate::error::{IpcErrorKind, ProxyError};

pub use crate::consts::service::OVERLAY_STORE_FILE_NAME;

/// Current store schema version.
pub const OVERLAY_STORE_VERSION: u32 = 1;
/// Maximum entries; least recently OK is evicted. canon.connect-carousel C6.
pub const OVERLAY_STORE_MAX_ENTRIES: usize = 16;

/// Why a store file could not be used. Callers treat every variant as an empty
/// store (and may rewrite it); none is fatal.
#[derive(Debug, Error)]
pub enum OverlayStoreError {
    /// Written by a newer build; not safe to interpret or overwrite blindly.
    #[error("overlay store version {found} is not supported (expected {OVERLAY_STORE_VERSION})")]
    UnsupportedVersion { found: u32 },
    #[error("overlay store is unreadable: {0}")]
    Invalid(#[from] serde_json::Error),
}

impl From<OverlayStoreError> for ProxyError {
    fn from(error: OverlayStoreError) -> Self {
        let code = match error {
            OverlayStoreError::UnsupportedVersion { .. } => "connect.overlay_store_version",
            OverlayStoreError::Invalid(_) => "connect.overlay_store_invalid",
        };
        ProxyError::with_debug(
            IpcErrorKind::InvalidInput,
            code,
            "Connection method store is unreadable",
            error.to_string(),
        )
    }
}

fn default_version() -> u32 {
    OVERLAY_STORE_VERSION
}

/// Last-good overlay for one profile. canon.connect-carousel C6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct OverlayEntry {
    pub identity: ProfileIdentity,
    #[serde(default)]
    pub overlay: ConnectOverlay,
    #[serde(default)]
    pub last_ok_at_unix: u64,
    #[serde(default)]
    pub consecutive_failures: u32,
}

/// `connect-overlays.json` schema. canon.connect-carousel C6.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct OverlayStore {
    #[serde(default = "default_version")]
    pub version: u32,
    #[serde(default)]
    pub entries: Vec<OverlayEntry>,
}

impl Default for OverlayStore {
    fn default() -> Self {
        Self {
            version: OVERLAY_STORE_VERSION,
            entries: Vec::new(),
        }
    }
}

impl OverlayStore {
    /// Entry for `identity`, if any.
    #[must_use]
    pub fn get(&self, identity: &ProfileIdentity) -> Option<&OverlayEntry> {
        self.entries.iter().find(|e| &e.identity == identity)
    }

    /// Records a verified overlay (resets failures) and enforces the LRU cap.
    pub fn upsert_ok(&mut self, identity: ProfileIdentity, overlay: ConnectOverlay, now_unix: u64) {
        let entry = OverlayEntry {
            identity,
            overlay,
            last_ok_at_unix: now_unix,
            consecutive_failures: 0,
        };
        match self
            .entries
            .iter_mut()
            .find(|e| e.identity == entry.identity)
        {
            Some(slot) => *slot = entry,
            None => self.entries.push(entry),
        }
        while self.entries.len() > OVERLAY_STORE_MAX_ENTRIES {
            // Oldest last_ok_at first; earliest position wins ties.
            if let Some(oldest) = self
                .entries
                .iter()
                .enumerate()
                .min_by_key(|(_, e)| e.last_ok_at_unix)
                .map(|(i, _)| i)
            {
                self.entries.remove(oldest);
            }
        }
    }

    /// Counts a failed use of the stored overlay; no-op when absent.
    pub fn mark_failed(&mut self, identity: &ProfileIdentity) {
        if let Some(e) = self.entries.iter_mut().find(|e| &e.identity == identity) {
            e.consecutive_failures = e.consecutive_failures.saturating_add(1);
        }
    }

    /// Parses the file; unknown fields are ignored, `{}` is an empty store.
    /// A `version` other than [`OVERLAY_STORE_VERSION`] is
    /// [`OverlayStoreError::UnsupportedVersion`]; use [`Self::from_json_or_empty`]
    /// to treat any error as an empty store.
    pub fn from_json(json: &str) -> Result<Self, OverlayStoreError> {
        let store: Self = serde_json::from_str(json)?;
        if store.version != OVERLAY_STORE_VERSION {
            return Err(OverlayStoreError::UnsupportedVersion {
                found: store.version,
            });
        }
        Ok(store)
    }

    /// Like [`Self::from_json`], but any error yields an empty store.
    #[must_use]
    pub fn from_json_or_empty(json: &str) -> Self {
        Self::from_json(json).unwrap_or_default()
    }

    /// Pretty JSON for atomic write by the caller.
    pub fn to_json_pretty(&self) -> Result<String, ProxyError> {
        serde_json::to_string_pretty(self).map_err(|error| {
            ProxyError::with_debug(
                IpcErrorKind::Internal,
                "connect.overlay_store_encode",
                "Connection method store could not be encoded",
                error.to_string(),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xray::connect::overlay::UtlsFingerprint;

    fn id(n: u16) -> ProfileIdentity {
        ProfileIdentity::from_parts("h", n, "u", "reality", "s", "tcp", "")
    }

    #[test]
    fn empty_and_versioned_only_load() {
        assert_eq!(
            OverlayStore::from_json("{}").unwrap(),
            OverlayStore::default()
        );
        let s = OverlayStore::from_json(r#"{"version":1}"#).unwrap();
        assert!(s.entries.is_empty());
        assert!(OverlayStore::from_json("not json").is_err());
    }

    #[test]
    fn future_or_zero_version_is_a_typed_error_and_empty_for_callers() {
        for v in [0u32, 2, 99] {
            let json = format!(r#"{{"version":{v},"entries":[]}}"#);
            assert!(matches!(
                OverlayStore::from_json(&json),
                Err(OverlayStoreError::UnsupportedVersion { found }) if found == v
            ));
            assert_eq!(
                OverlayStore::from_json_or_empty(&json),
                OverlayStore::default()
            );
        }
        assert_eq!(
            OverlayStore::from_json_or_empty("garbage"),
            OverlayStore::default()
        );
        let err: ProxyError = OverlayStoreError::UnsupportedVersion { found: 2 }.into();
        assert_eq!(err.code, "connect.overlay_store_version");
    }

    #[test]
    fn legacy_entry_missing_optional_fields_loads() {
        let json = format!(
            r#"{{"version":1,"entries":[{{"identity":"{}"}}]}}"#,
            id(7).as_str()
        );
        let store = OverlayStore::from_json(&json).unwrap();
        let entry = store.get(&id(7)).unwrap();
        assert!(entry.overlay.is_verbatim());
        assert_eq!((entry.last_ok_at_unix, entry.consecutive_failures), (0, 0));
    }

    #[test]
    fn unknown_fields_tolerated_and_roundtrip() {
        let mut s = OverlayStore::default();
        let o = ConnectOverlay {
            fingerprint: Some(UtlsFingerprint::Safari),
            ..Default::default()
        };
        s.upsert_ok(id(1), o, 10);
        s.mark_failed(&id(1));
        let json = s.to_json_pretty().unwrap();
        assert_eq!(OverlayStore::from_json(&json).unwrap(), s);
        let mut v: serde_json::Value = serde_json::from_str(&json).unwrap();
        v["future"] = serde_json::json!(1);
        v["entries"][0]["future"] = serde_json::json!("x");
        let back = OverlayStore::from_json(&v.to_string()).unwrap();
        assert_eq!(back, s);
        assert_eq!(back.get(&id(1)).unwrap().consecutive_failures, 1);
    }

    #[test]
    fn upsert_replaces_and_resets_failures() {
        let mut s = OverlayStore::default();
        s.upsert_ok(id(1), ConnectOverlay::default(), 1);
        s.mark_failed(&id(1));
        s.upsert_ok(
            id(1),
            ConnectOverlay {
                hello_fragment: true,
                ..Default::default()
            },
            2,
        );
        assert_eq!(s.entries.len(), 1);
        let e = s.get(&id(1)).unwrap();
        assert!(e.overlay.hello_fragment);
        assert_eq!((e.last_ok_at_unix, e.consecutive_failures), (2, 0));
        s.mark_failed(&id(99)); // absent: no-op
    }

    #[test]
    fn lru_cap_evicts_oldest_last_ok() {
        let mut s = OverlayStore::default();
        // Insert out of time order so eviction is by timestamp, not position.
        for n in 0..OVERLAY_STORE_MAX_ENTRIES as u16 {
            s.upsert_ok(id(n), ConnectOverlay::default(), 100 + u64::from(n));
        }
        s.upsert_ok(id(0), ConnectOverlay::default(), 500); // refresh oldest
        s.upsert_ok(id(1000), ConnectOverlay::default(), 600);
        assert_eq!(s.entries.len(), OVERLAY_STORE_MAX_ENTRIES);
        assert!(s.get(&id(0)).is_some());
        assert!(s.get(&id(1)).is_none(), "oldest last_ok (101) evicted");
        assert!(s.get(&id(1000)).is_some());
    }
}
