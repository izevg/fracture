//! Accepts a discovery advertisement only for the exact subscription bytes and origin.

use std::future::Future;

use proxy_core::protocol::subscription_body::relay_profile_fingerprints;
use proxy_core::relay::{
    parse_manifest_v1, subscription_digest, validate_capabilities_url,
    validate_revision_transition, Digest256, ManifestV1, FRACTURE_CAPABILITIES_HEADER,
    FRACTURE_DISCOVERY_HEADER, FRACTURE_DISCOVERY_VERSION, MAX_MANIFEST_TTL_SECS,
};
use proxy_core::{IpcErrorKind, ProxyError, SubscriptionSource};
use reqwest::{header::HeaderMap, redirect::Policy, StatusCode, Url};

use super::fetch::{
    fetch_subscription_content, request_error, subscription_client, subscription_request,
};
use crate::state::InnerState;

const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const REVOKED: &str = "relay.discovery_revoked";

// URLs and manifest bytes may contain credentials. This type deliberately has no Debug.
#[derive(Clone)]
pub(crate) struct Announcement {
    source: Url,
    digest: Digest256,
    revision: u64,
    expires_at: i64,
    manifest: Vec<u8>,
    available: bool,
}

impl Announcement {
    fn bound_manifest(
        &self,
        source: &SubscriptionSource,
        committed_body_digest: Option<&Digest256>,
        now: i64,
    ) -> Option<ManifestV1> {
        if !self.is_bound_to(source, committed_body_digest, now) {
            return None;
        }
        parse_manifest_v1(&self.manifest)
            .ok()
            .map(|parsed| parsed.manifest)
    }

    fn is_bound_to(
        &self,
        source: &SubscriptionSource,
        committed_body_digest: Option<&Digest256>,
        now: i64,
    ) -> bool {
        let SubscriptionSource::Url { url } = source else {
            return false;
        };
        self.available
            && self.expires_at > now
            && self.expires_at <= now.saturating_add(MAX_MANIFEST_TTL_SECS)
            && committed_body_digest == Some(&self.digest)
            && Url::parse(url.trim()).ok().as_ref() == Some(&self.source)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommittedBody {
    pub(crate) digest: Digest256,
    pub(crate) profiles: Vec<proxy_core::relay::ProfileFingerprint>,
}

pub(super) fn commit(state: &mut InnerState, announcement: Option<Announcement>, raw_body: &str) {
    if let Some(cache) = state.subscription_cache.as_mut() {
        cache.relay_body = announcement
            .as_ref()
            .filter(|entry| entry.available)
            .map(|entry| CommittedBody {
                digest: entry.digest.clone(),
                profiles: relay_profile_fingerprints(raw_body),
            });
    }
    state.relay_announcement = announcement;
}

/// Reads only capabilities verified for the current in-memory subscription transaction.
pub(crate) fn committed_manifest(
    state: &InnerState,
    now: i64,
) -> Option<(ManifestV1, &CommittedBody)> {
    let source = state.config.subscription_source.as_ref()?;
    let body = state.subscription_cache.as_ref()?.relay_body.as_ref()?;
    let manifest =
        state
            .relay_announcement
            .as_ref()?
            .bound_manifest(source, Some(&body.digest), now)?;
    Some((manifest, body))
}

pub(crate) fn revision_is_current(state: &InnerState, revision: u64, now: i64) -> bool {
    let Some(source) = state.config.subscription_source.as_ref() else {
        return false;
    };
    let digest = state
        .subscription_cache
        .as_ref()
        .and_then(|cache| cache.relay_body.as_ref())
        .map(|body| &body.digest);
    state
        .relay_announcement
        .as_ref()
        .is_some_and(|announcement| {
            announcement.revision == revision && announcement.is_bound_to(source, digest, now)
        })
}

pub(crate) struct Download {
    pub(super) body: String,
    pub(super) announcement: Option<Announcement>,
    withdraw: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RequestKind {
    Subscription,
    Manifest,
}

struct Response {
    url: Url,
    status: StatusCode,
    headers: HeaderMap,
    body: Vec<u8>,
}

pub(super) async fn download(
    state: &mut InnerState,
    source: &SubscriptionSource,
) -> Result<Download, ProxyError> {
    let url = match source {
        SubscriptionSource::Url { url } => Url::parse(url.trim()).ok().filter(|url| {
            url.scheme() == "https"
                && url.username().is_empty()
                && url.password().is_none()
                && url.fragment().is_none()
        }),
        _ => None,
    };
    let Some(url) = url else {
        return fetch_subscription_content(source)
            .await
            .map(|body| Download {
                body,
                announcement: None,
                withdraw: false,
            });
    };
    let previous = state
        .relay_announcement
        .as_ref()
        .filter(|entry| entry.source == url);
    let root = state.discovery_root();
    let result = negotiate(
        &url,
        previous,
        chrono::Utc::now().timestamp(),
        |url, kind| request(url, kind, root),
    )
    .await;
    if previous.is_some() {
        match &result {
            Err(error) if error.code == REVOKED => state.relay_announcement = inactive(previous),
            Ok(download) if download.withdraw => {
                state.relay_announcement = download.announcement.clone();
            }
            _ => {}
        }
    }
    result
}

async fn negotiate<F, Fut>(
    url: &Url,
    previous: Option<&Announcement>,
    now: i64,
    mut get: F,
) -> Result<Download, ProxyError>
where
    F: FnMut(Url, RequestKind) -> Fut,
    Fut: Future<Output = Result<Response, ProxyError>>,
{
    for attempt in 0..2 {
        let first = get(url.clone(), RequestKind::Subscription).await?;
        if !first.status.is_success() {
            let code = if revoked(first.status) && first.url.origin() == url.origin() {
                REVOKED
            } else {
                "subscription.fetch_failed"
            };
            return Err(fetch_error(code, format!("HTTP {}", first.status.as_u16())));
        }
        let digest = subscription_digest(&first.body);
        let body = String::from_utf8_lossy(&first.body).into_owned();
        let Some(companion) = companion_url(url, &first) else {
            return Ok(direct(body, previous, first.url.origin() == url.origin()));
        };
        let second = match get(companion, RequestKind::Manifest).await {
            Ok(response) => response,
            Err(_) => return Ok(on_unavailable(body, previous, &digest, now)),
        };
        if second.url.origin() != url.origin() {
            return Ok(direct(body, previous, false));
        }
        match second.status {
            StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => {
                return Ok(direct(body, previous, true));
            }
            StatusCode::CONFLICT | StatusCode::GONE if attempt == 0 => continue,
            StatusCode::TOO_MANY_REQUESTS | StatusCode::REQUEST_TIMEOUT => {
                return Ok(on_unavailable(body, previous, &digest, now));
            }
            status if status.is_server_error() => {
                return Ok(on_unavailable(body, previous, &digest, now));
            }
            status if !status.is_success() => return Ok(direct(body, previous, false)),
            _ => {}
        }
        let Ok(parsed) = parse_manifest_v1(&second.body) else {
            return Ok(direct(body, previous, false));
        };
        let manifest = parsed.manifest;
        if manifest.subscription_digest != digest && attempt == 0 {
            continue;
        }
        if manifest.subscription_digest != digest
            || manifest.expires_at <= now
            || manifest.expires_at > now.saturating_add(MAX_MANIFEST_TTL_SECS)
            || validate_revision_transition(
                previous.map(|entry| (entry.revision, entry.manifest.as_slice())),
                manifest.revision,
                &second.body,
            )
            .is_err()
        {
            return Ok(direct(body, previous, false));
        }
        let available = manifest
            .profiles
            .iter()
            .any(|profile| !profile.transports.is_empty());
        return Ok(Download {
            body,
            announcement: Some(Announcement {
                source: url.clone(),
                digest,
                revision: manifest.revision,
                expires_at: manifest.expires_at,
                manifest: second.body,
                available,
            }),
            withdraw: !available,
        });
    }
    unreachable!("the final discovery attempt returns an outcome")
}

fn direct(body: String, previous: Option<&Announcement>, withdraw: bool) -> Download {
    Download {
        body,
        announcement: inactive(previous),
        withdraw,
    }
}

fn inactive(previous: Option<&Announcement>) -> Option<Announcement> {
    previous.cloned().map(|mut entry| {
        entry.available = false;
        entry
    })
}

fn on_unavailable(
    body: String,
    previous: Option<&Announcement>,
    digest: &Digest256,
    now: i64,
) -> Download {
    let announcement = match previous {
        Some(entry)
            if entry.available
                && &entry.digest == digest
                && now < entry.expires_at
                && entry.expires_at <= now.saturating_add(MAX_MANIFEST_TTL_SECS) =>
        {
            Some(entry.clone())
        }
        _ => inactive(previous),
    };
    Download {
        body,
        announcement,
        withdraw: false,
    }
}

fn revoked(status: StatusCode) -> bool {
    status == StatusCode::UNAUTHORIZED || status == StatusCode::FORBIDDEN
}

fn companion_url(base: &Url, response: &Response) -> Option<Url> {
    if response.url.origin() != base.origin() {
        return None;
    }
    let mut headers = response
        .headers
        .get_all(FRACTURE_CAPABILITIES_HEADER)
        .iter();
    let header = headers.next()?.to_str().ok()?;
    if headers.next().is_some() {
        return None;
    }
    validate_capabilities_url(base.as_str(), header).ok()
}

async fn request(
    url: Url,
    kind: RequestKind,
    root: Option<&reqwest::Certificate>,
) -> Result<Response, ProxyError> {
    let builder = match kind {
        RequestKind::Subscription => subscription_client(),
        RequestKind::Manifest => subscription_client().redirect(Policy::none()),
    };
    let builder = match root {
        Some(root) => builder.add_root_certificate(root.clone()),
        None => builder,
    };
    let client = builder.build().map_err(|error| request_error(&error))?;
    let req = subscription_request(&client, url.as_str())
        .header(reqwest::header::ACCEPT_ENCODING, "identity");
    let req = match kind {
        RequestKind::Subscription => {
            req.header(FRACTURE_DISCOVERY_HEADER, FRACTURE_DISCOVERY_VERSION)
        }
        RequestKind::Manifest => req,
    };
    let mut response = req.send().await.map_err(|error| request_error(&error))?;
    let url = response.url().clone();
    let status = response.status();
    let headers = response.headers().clone();
    let mut body = Vec::new();
    if status.is_success() {
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|error| request_error(&error))?
        {
            if kind == RequestKind::Manifest
                && body.len().saturating_add(chunk.len()) > MAX_MANIFEST_BYTES
            {
                return Err(fetch_error(
                    "relay.manifest_too_large",
                    "response limit".into(),
                ));
            }
            body.extend_from_slice(&chunk);
        }
    }
    Ok(Response {
        url,
        status,
        headers,
        body,
    })
}

fn fetch_error(code: &str, detail: String) -> ProxyError {
    ProxyError::with_debug(
        IpcErrorKind::Internal,
        code,
        "Failed to download subscription",
        detail,
    )
}

#[cfg(test)]
mod tests;
