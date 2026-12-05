//! Atomic `0600` disk persistence for Desktop relay discovery announcements
//! (`relay-announcement.json`) so verified relay paths survive daemon restarts
//! until their natural manifest expiry or revision update.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use proxy_core::relay::{Digest256, ProfileFingerprint};
use reqwest::Url;
use serde::{Deserialize, Serialize};

use super::{Announcement, CommittedBody};

const ANNOUNCEMENT_FILE: &str = "relay-announcement.json";
const STORE_VERSION: u32 = 1;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
struct StoredAnnouncement {
    version: u32,
    source_url: String,
    digest: Digest256,
    revision: u64,
    expires_at: i64,
    manifest_json: String,
    available: bool,
    #[serde(default)]
    profiles: Vec<ProfileFingerprint>,
}

pub(super) fn announcement_path(state_dir: &Path) -> PathBuf {
    state_dir.join(ANNOUNCEMENT_FILE)
}

/// Atomically persists the verified announcement + profile fingerprints with `0600` permissions.
pub(super) fn save(
    state_dir: &Path,
    announcement: &Announcement,
    profiles: &[ProfileFingerprint],
) -> std::io::Result<()> {
    let Ok(manifest_json) = String::from_utf8(announcement.manifest.clone()) else {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "manifest bytes are not UTF-8",
        ));
    };
    let path = announcement_path(state_dir);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let stored = StoredAnnouncement {
        version: STORE_VERSION,
        source_url: announcement.source.as_str().to_owned(),
        digest: announcement.digest.clone(),
        revision: announcement.revision,
        expires_at: announcement.expires_at,
        manifest_json,
        available: announcement.available,
        profiles: profiles.to_vec(),
    };
    let bytes = serde_json::to_vec(&stored).map_err(std::io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&bytes)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, &path)
}

/// Loads a previously persisted announcement + committed body if intact and valid.
pub(super) fn load(state_dir: &Path) -> Option<(Announcement, Option<CommittedBody>)> {
    let path = announcement_path(state_dir);
    let raw = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(%error, "relay announcement store unreadable");
            return None;
        }
    };
    let stored = match serde_json::from_slice::<StoredAnnouncement>(&raw) {
        Ok(s) if s.version == STORE_VERSION => s,
        Ok(_) => return None,
        Err(error) => {
            tracing::warn!(%error, "relay announcement store corrupt; ignoring");
            return None;
        }
    };
    let source = Url::parse(&stored.source_url).ok()?;
    let committed = if stored.available && !stored.profiles.is_empty() {
        Some(CommittedBody {
            digest: stored.digest.clone(),
            profiles: stored.profiles,
        })
    } else {
        None
    };
    let announcement = Announcement {
        source,
        digest: stored.digest,
        revision: stored.revision,
        expires_at: stored.expires_at,
        manifest: stored.manifest_json.into_bytes(),
        available: stored.available,
    };
    Some((announcement, committed))
}

/// Removes the persisted announcement file (best-effort).
pub(super) fn clear(state_dir: &Path) {
    let _ = fs::remove_file(announcement_path(state_dir));
}
