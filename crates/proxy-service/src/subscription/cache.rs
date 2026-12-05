//! Persisted parsed subscription (`subscription-cache.json`).
//!
//! The network is touched only by Install/Update (which call [`store`]) and by the
//! one-shot upgrade path in [`ensure_links`] when no cache exists for the configured source.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};
use proxy_core::protocol::subscription_body::{parse_subscription, ServerAuto};
use proxy_core::{IpcErrorKind, ProxyError, SubscriptionSource};
use serde::{Deserialize, Serialize};

use super::fetch::fetch_subscription_content;
use crate::state::InnerState;

const CACHE_FILE: &str = "subscription-cache.json";
const CACHE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SubscriptionCache {
    pub version: u32,
    pub fetched_at: DateTime<Utc>,
    /// Hash of the source the links were fetched from; mismatch invalidates the cache.
    pub source_fingerprint: String,
    pub links: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_auto: Option<ServerAuto>,
    /// Couples the in-memory cache to the verified discovery transaction.
    #[serde(skip)]
    pub(super) relay_body: Option<super::discovery::CommittedBody>,
}

impl SubscriptionCache {
    pub fn new(
        source: &SubscriptionSource,
        links: Vec<String>,
        server_auto: Option<ServerAuto>,
    ) -> Self {
        Self {
            version: CACHE_VERSION,
            fetched_at: Utc::now(),
            source_fingerprint: fingerprint(source),
            links,
            server_auto,
            relay_body: None,
        }
    }

    fn matches(&self, source: &SubscriptionSource) -> bool {
        self.version == CACHE_VERSION && self.source_fingerprint == fingerprint(source)
    }
}

pub fn cache_path(state_dir: &Path) -> PathBuf {
    state_dir.join(CACHE_FILE)
}

/// Stable (FNV-1a 64) fingerprint; the cache must not embed the secret source itself.
pub fn fingerprint(source: &SubscriptionSource) -> String {
    let (tag, value) = match source {
        SubscriptionSource::Url { url } => ("url", url.trim()),
        SubscriptionSource::Inline { body } => ("inline", body.trim()),
        SubscriptionSource::LocalFile { path } => ("file", path.trim()),
    };
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in tag.bytes().chain([0u8]).chain(value.bytes()) {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

fn load(path: &Path) -> Option<SubscriptionCache> {
    let content = match fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return None,
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "subscription cache unreadable");
            return None;
        }
    };
    match serde_json::from_str(&content) {
        Ok(cache) => Some(cache),
        Err(error) => {
            tracing::warn!(path = %path.display(), %error, "subscription cache corrupt; refetching");
            None
        }
    }
}

fn persist(path: &Path, cache: &SubscriptionCache) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)?;
    let tmp = path.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(cache).map_err(std::io::Error::other)?;
    {
        let mut file = fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(&body)?;
        file.sync_all()?;
    }
    fs::rename(&tmp, path)
}

/// Records freshly fetched links as the cache for `source` (memory + disk).
///
/// If the disk write fails the in-memory copy is dropped too, so disk and memory
/// never disagree on the fingerprint (the next read refetches once).
pub fn store(
    state: &mut InnerState,
    source: &SubscriptionSource,
    links: Vec<String>,
    server_auto: Option<ServerAuto>,
) {
    let cache = SubscriptionCache::new(source, links, server_auto);
    match persist(&cache_path(&state.state_dir), &cache) {
        Ok(()) => state.subscription_cache = Some(cache),
        Err(error) => {
            tracing::warn!(%error, "failed to persist subscription cache; dropping in-memory copy");
            state.subscription_cache = None;
        }
    }
}

pub(super) fn server_auto_for<'a>(
    state: &'a InnerState,
    links: &[String],
) -> Option<&'a ServerAuto> {
    let cache = state.subscription_cache.as_ref()?;
    let source = state.config.subscription_source.as_ref()?;
    if cache.matches(source) && cache.links == links {
        cache.server_auto.as_ref()
    } else {
        None
    }
}

/// Drops the cache (subscription deleted).
pub fn clear(state: &mut InnerState) {
    state.subscription_cache = None;
    let _ = fs::remove_file(cache_path(&state.state_dir));
}

/// Returns cached links for the configured source without any network I/O, if present.
///
/// The disk read runs on the blocking pool: the actor must not stall on file I/O.
pub(crate) async fn cached_links(state: &mut InnerState) -> Option<Vec<String>> {
    let source = state.config.subscription_source.clone()?;
    if let Some(cache) = state.subscription_cache.as_ref() {
        if cache.matches(&source) {
            return Some(cache.links.clone());
        }
    }
    let path = cache_path(&state.state_dir);
    let state_dir = state.state_dir.clone();
    let (loaded, persisted_announcement) = tokio::task::spawn_blocking(move || {
        let cache = load(&path);
        let announcement = super::discovery::load_persisted(&state_dir);
        (cache, announcement)
    })
    .await
    .ok()?;
    let disk = loaded.filter(|cache| cache.matches(&source))?;
    let links = disk.links.clone();
    state.subscription_cache = Some(disk);
    super::discovery::apply_persisted(state, persisted_announcement);
    Some(links)
}

/// Links for the configured source: cache first; a missing cache (upgrade path) costs one fetch.
pub async fn ensure_links(state: &mut InnerState) -> Result<Vec<String>, ProxyError> {
    let source = state.config.subscription_source.clone().ok_or_else(|| {
        ProxyError::new(
            IpcErrorKind::NotFound,
            "subscription.not_installed",
            "No subscription is installed",
        )
    })?;
    if let Some(links) = cached_links(state).await {
        return Ok(links);
    }
    let content = fetch_subscription_content(&source).await?;
    let (links, server_auto) = parse_subscription(&content);
    // An empty result is cached too, so repeat calls fail fast without refetching.
    store(state, &source, links.clone(), server_auto);
    Ok(links)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_differs_per_source_and_hides_value() {
        let a = fingerprint(&SubscriptionSource::Url {
            url: "https://a.example/sub".into(),
        });
        let b = fingerprint(&SubscriptionSource::Url {
            url: "https://b.example/sub".into(),
        });
        assert_ne!(a, b);
        assert!(!a.contains("example"));
        assert_eq!(a.len(), 16);
    }

    #[test]
    fn persist_roundtrip() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = cache_path(dir.path());
        let source = SubscriptionSource::Inline { body: "x".into() };
        let cache = SubscriptionCache::new(&source, vec!["vless://a".into()], None);
        persist(&path, &cache).expect("persist");
        assert_eq!(load(&path), Some(cache));
    }
}
