//! Two-GET same-origin HTTPS discovery transport (`Fracture-Discovery: 1` and
//! `Fracture-Capabilities`) delegating URL, manifest, and revision validation to `proxy_core::relay`.

use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proxy_core::relay::{
    parse_manifest_v1, subscription_digest, validate_capabilities_url,
    validate_revision_transition, Digest256, RelayError, FRACTURE_CAPABILITIES_HEADER,
    FRACTURE_DISCOVERY_HEADER, FRACTURE_DISCOVERY_VERSION,
};
use reqwest::header::{HeaderMap, CONTENT_TYPE};
use reqwest::redirect::Policy;
use reqwest::Url;

use super::{normalized_url_eq, DiscoveryError, RevisionWatermark, StoredRelayManifest};

const USER_AGENT: &str = "fracture-mobile/0.1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DISCOVERY_TOTAL_DEADLINE: Duration = Duration::from_secs(30);
pub const MAX_SUBSCRIPTION_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiscoveryFetchOutcome {
    /// No `Fracture-Capabilities` header returned; Direct path only.
    DirectOnly { content: String },
    /// Two-GET discovery verified a manifest bound to GET #1's exact bytes.
    WithManifest {
        content: String,
        stored_manifest: StoredRelayManifest,
    },
}

/// Validates and resolves `Fracture-Capabilities` against the configured HTTPS origin
/// using `proxy_core::relay::validate_capabilities_url`.
pub fn resolve_capabilities_url(
    configured_url: &Url,
    effective_first_url: &Url,
    headers: &HeaderMap,
) -> Result<Option<Url>, DiscoveryError> {
    let mut values = headers.get_all(FRACTURE_CAPABILITIES_HEADER).iter();
    let Some(first) = values.next() else {
        return Ok(None);
    };
    if values.next().is_some() {
        return Err(DiscoveryError::DuplicateCapabilitiesHeader);
    }
    if configured_url.scheme() != "https" || effective_first_url.scheme() != "https" {
        return Err(DiscoveryError::HttpsRequired);
    }
    if configured_url.origin() != effective_first_url.origin() {
        return Err(DiscoveryError::Relay(RelayError::InvalidCapabilitiesUrl(
            "first GET redirected across origins",
        )));
    }
    let raw = first
        .to_str()
        .map_err(|_| RelayError::InvalidCapabilitiesUrl("non-ASCII header value"))?;
    let resolved = validate_capabilities_url(effective_first_url.as_str(), raw)?;
    Ok(Some(resolved))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SecondStatusAction {
    Proceed,
    RetryPair,
    DegradeUnavailable,
}

fn classify_second_status(
    status: reqwest::StatusCode,
    attempt: usize,
) -> Result<SecondStatusAction, DiscoveryError> {
    if status.is_redirection() {
        return Err(DiscoveryError::RedirectForbidden);
    }
    let code = status.as_u16();
    if code == 409 || code == 410 {
        if attempt == 0 {
            return Ok(SecondStatusAction::RetryPair);
        }
        return Err(DiscoveryError::HttpStatus(code));
    }
    if code == 401 || code == 403 {
        return Err(DiscoveryError::Revoked(code));
    }
    if code == 408 || code == 429 || status.is_server_error() {
        return Ok(SecondStatusAction::DegradeUnavailable);
    }
    if !status.is_success() {
        return Err(DiscoveryError::HttpStatus(code));
    }
    Ok(SecondStatusAction::Proceed)
}

fn degrade_second_unavailable(
    configured_url: &Url,
    content: String,
    actual_digest: &Digest256,
    stored_manifest: Option<&StoredRelayManifest>,
) -> DiscoveryFetchOutcome {
    let now = now_unix_secs();
    if let Some(prev) = stored_manifest.filter(|prev| {
        normalized_url_eq(&prev.source_url, configured_url.as_str())
            && &prev.raw_subscription_digest == actual_digest
            && prev.manifest.expires_at > now
            && prev.manifest.expires_at
                <= now.saturating_add(proxy_core::relay::MAX_MANIFEST_TTL_SECS)
    }) {
        return DiscoveryFetchOutcome::WithManifest {
            content,
            stored_manifest: prev.clone(),
        };
    }
    DiscoveryFetchOutcome::DirectOnly { content }
}

fn now_unix_secs() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

fn is_json_content_type(headers: &HeaderMap) -> bool {
    let Some(raw) = headers.get(CONTENT_TYPE).and_then(|v| v.to_str().ok()) else {
        return false;
    };
    let media_type = raw.split(';').next().unwrap_or("").trim();
    media_type.eq_ignore_ascii_case("application/json")
}

static FIRST_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
static SECOND_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

fn build_first_client() -> Result<&'static reqwest::Client, DiscoveryError> {
    if let Some(client) = FIRST_CLIENT.get() {
        return Ok(client);
    }
    // Allow standard redirects for legacy Direct URLs without discovery; if `Fracture-Capabilities`
    // is present on the response, `resolve_capabilities_url` enforces HTTPS + same-origin against
    // the configured URL after GET #1 completes. Total deadline is enforced via `timeout_at`.
    let built = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .no_proxy()
        .redirect(Policy::limited(5))
        .build()
        .map_err(|err| DiscoveryError::Transport(sanitize_transport_error(&err).to_string()))?;
    Ok(FIRST_CLIENT.get_or_init(|| built))
}

fn build_second_client() -> Result<&'static reqwest::Client, DiscoveryError> {
    if let Some(client) = SECOND_CLIENT.get() {
        return Ok(client);
    }
    let built = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .no_proxy()
        .redirect(Policy::none())
        .build()
        .map_err(|err| DiscoveryError::Transport(sanitize_transport_error(&err).to_string()))?;
    Ok(SECOND_CLIENT.get_or_init(|| built))
}

async fn read_bounded_body(
    mut resp: reqwest::Response,
    max_bytes: usize,
    deadline: tokio::time::Instant,
) -> Result<Vec<u8>, DiscoveryError> {
    if let Some(len) = resp.content_length() {
        if len > u64::try_from(max_bytes).unwrap_or(u64::MAX) {
            return Err(DiscoveryError::InvalidResponseFormat);
        }
    }
    let mut out = Vec::new();
    loop {
        let next = tokio::time::timeout_at(deadline, resp.chunk())
            .await
            .map_err(|_| DiscoveryError::Transport("request timed out".to_string()))?;
        let Some(chunk) = next
            .map_err(|err| DiscoveryError::Transport(sanitize_transport_error(&err).to_string()))?
        else {
            break;
        };
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(DiscoveryError::InvalidResponseFormat);
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

fn validate_revision_with_watermark(
    stored_manifest: Option<&StoredRelayManifest>,
    watermark: Option<&RevisionWatermark>,
    configured_url: &Url,
    incoming_revision: u64,
    manifest_bytes: &[u8],
) -> Result<(), DiscoveryError> {
    let prev = stored_manifest
        .filter(|prev| normalized_url_eq(&prev.source_url, configured_url.as_str()))
        .map(|prev| (prev.manifest.revision, prev.raw_manifest_json.as_bytes()));
    validate_revision_transition(prev, incoming_revision, manifest_bytes)?;
    if let Some(wm) = watermark {
        if incoming_revision < wm.highest_revision {
            return Err(DiscoveryError::Relay(RelayError::RevisionRollback {
                previous: wm.highest_revision,
                incoming: incoming_revision,
            }));
        }
        if incoming_revision == wm.highest_revision {
            let incoming_sha: Digest256 = subscription_digest(manifest_bytes);
            if incoming_sha != wm.manifest_sha256 {
                return Err(DiscoveryError::Relay(RelayError::RevisionBytesMismatch {
                    revision: incoming_revision,
                }));
            }
        }
    }
    Ok(())
}

/// Converts a `reqwest::Error` to a fixed category string without ever formatting `err.url()`
/// or request targets (which contain opaque subscription tokens and capability tickets).
fn sanitize_transport_error(err: &reqwest::Error) -> &'static str {
    if err.is_timeout() {
        "request timed out"
    } else if err.is_connect() {
        "connection failed"
    } else if err.is_redirect() {
        "redirect rejected"
    } else if err.is_body() || err.is_decode() {
        "response stream failed"
    } else if err.is_request() {
        "request failed"
    } else {
        "transport failed"
    }
}

fn classify_first_revocation(
    configured_url: &Url,
    response_url: &Url,
    status: u16,
) -> DiscoveryError {
    // Only authoritative same-origin HTTPS 401/403 revokes stored credentials/bindings;
    // a cross-origin redirect returning 401/403 is surfaced as a non-revoking HTTP error.
    if configured_url.scheme() == "https"
        && response_url.scheme() == "https"
        && response_url.origin() == configured_url.origin()
    {
        DiscoveryError::Revoked(status)
    } else {
        DiscoveryError::HttpStatus(status)
    }
}

/// Executes the two-GET discovery exchange (`Fracture-Discovery: 1` + `Fracture-Capabilities`),
/// retrying the full pair once on HTTP 409, HTTP 410, or `subscription_digest` race mismatch.
///
/// Logs never include request targets, `Fracture-Capabilities` header values, or bodies.
pub async fn fetch_with_discovery(
    raw_url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
) -> Result<DiscoveryFetchOutcome, DiscoveryError> {
    fetch_with_discovery_limits(
        raw_url,
        stored_manifest,
        None,
        0,
        DISCOVERY_TOTAL_DEADLINE,
        MAX_SUBSCRIPTION_BYTES,
        MAX_MANIFEST_BYTES,
    )
    .await
}

pub async fn fetch_with_discovery_checked(
    raw_url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
    watermark: Option<&RevisionWatermark>,
    watermark_clock_unix: i64,
) -> Result<DiscoveryFetchOutcome, DiscoveryError> {
    fetch_with_discovery_limits(
        raw_url,
        stored_manifest,
        watermark,
        watermark_clock_unix,
        DISCOVERY_TOTAL_DEADLINE,
        MAX_SUBSCRIPTION_BYTES,
        MAX_MANIFEST_BYTES,
    )
    .await
}

async fn fetch_with_discovery_limits(
    raw_url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
    watermark: Option<&RevisionWatermark>,
    watermark_clock_unix: i64,
    total_deadline: Duration,
    max_sub_bytes: usize,
    max_manifest_bytes: usize,
) -> Result<DiscoveryFetchOutcome, DiscoveryError> {
    let configured_url = Url::parse(raw_url.trim())
        .map_err(|_| RelayError::InvalidSubscriptionOrigin("malformed URL"))?;
    let first_client = build_first_client()?;
    let second_client = build_second_client()?;
    let deadline = tokio::time::Instant::now() + total_deadline;

    for attempt in 0..2 {
        let first_resp = tokio::time::timeout_at(
            deadline,
            first_client
                .get(configured_url.clone())
                .header(FRACTURE_DISCOVERY_HEADER, FRACTURE_DISCOVERY_VERSION)
                .send(),
        )
        .await
        .map_err(|_| DiscoveryError::Transport("request timed out".to_string()))?
        .map_err(|err| DiscoveryError::Transport(sanitize_transport_error(&err).to_string()))?;

        let first_status = first_resp.status();
        if first_status.as_u16() == 401 || first_status.as_u16() == 403 {
            return Err(classify_first_revocation(
                &configured_url,
                first_resp.url(),
                first_status.as_u16(),
            ));
        }
        if !first_status.is_success() {
            return Err(DiscoveryError::HttpStatus(first_status.as_u16()));
        }

        let effective_first_url = first_resp.url().clone();
        let first_headers = first_resp.headers().clone();
        let body_bytes = read_bounded_body(first_resp, max_sub_bytes, deadline).await?;
        let actual_digest = subscription_digest(&body_bytes);
        let content =
            String::from_utf8(body_bytes).map_err(|_| DiscoveryError::InvalidResponseFormat)?;

        let Some(cap_url) =
            resolve_capabilities_url(&configured_url, &effective_first_url, &first_headers)?
        else {
            return Ok(DiscoveryFetchOutcome::DirectOnly { content });
        };

        let second_resp =
            match tokio::time::timeout_at(deadline, second_client.get(cap_url).send()).await {
                Ok(Ok(resp)) => resp,
                Ok(Err(_)) | Err(_) => {
                    return Ok(degrade_second_unavailable(
                        &configured_url,
                        content,
                        &actual_digest,
                        stored_manifest,
                    ));
                }
            };

        match classify_second_status(second_resp.status(), attempt)? {
            SecondStatusAction::RetryPair => continue,
            SecondStatusAction::DegradeUnavailable => {
                return Ok(degrade_second_unavailable(
                    &configured_url,
                    content,
                    &actual_digest,
                    stored_manifest,
                ));
            }
            SecondStatusAction::Proceed => {}
        }
        if !is_json_content_type(second_resp.headers()) {
            return Err(DiscoveryError::InvalidResponseFormat);
        }

        let manifest_bytes = read_bounded_body(second_resp, max_manifest_bytes, deadline).await?;
        let raw_manifest_json = String::from_utf8(manifest_bytes.clone())
            .map_err(|_| DiscoveryError::InvalidResponseFormat)?;

        let parsed = parse_manifest_v1(&manifest_bytes)?;
        let raw_now = now_unix_secs();
        let prev_updated = stored_manifest
            .filter(|prev| normalized_url_eq(&prev.source_url, configured_url.as_str()))
            .map_or(0, |prev| prev.updated_at_unix);
        let wm_updated = watermark.map_or(0, |wm| wm.updated_at_unix);
        let effective_now = raw_now
            .max(prev_updated)
            .max(wm_updated)
            .max(watermark_clock_unix);
        if parsed.manifest.expires_at <= effective_now {
            return Err(DiscoveryError::Relay(RelayError::ManifestExpired {
                expires_at: parsed.manifest.expires_at,
                now_unix: effective_now,
            }));
        }
        if parsed.manifest.expires_at
            > raw_now.saturating_add(proxy_core::relay::MAX_MANIFEST_TTL_SECS)
        {
            return Err(DiscoveryError::Relay(
                RelayError::ManifestExpiryExceedsMaxTtl {
                    expires_at: parsed.manifest.expires_at,
                    now_unix: raw_now,
                    max_ttl_secs: proxy_core::relay::MAX_MANIFEST_TTL_SECS,
                },
            ));
        }
        if parsed.manifest.subscription_digest != actual_digest {
            if attempt == 0 {
                continue;
            }
            return Err(DiscoveryError::Relay(
                RelayError::SubscriptionDigestMismatch,
            ));
        }

        validate_revision_with_watermark(
            stored_manifest,
            watermark,
            &configured_url,
            parsed.manifest.revision,
            manifest_bytes.as_slice(),
        )?;

        return Ok(DiscoveryFetchOutcome::WithManifest {
            content,
            stored_manifest: StoredRelayManifest {
                source_url: configured_url.to_string(),
                origin: configured_url.origin().ascii_serialization(),
                raw_manifest_json,
                raw_subscription_digest: actual_digest,
                manifest: parsed.manifest,
                updated_at_unix: effective_now,
            },
        });
    }

    Err(DiscoveryError::Relay(
        RelayError::SubscriptionDigestMismatch,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use reqwest::header::HeaderValue;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn resolves_valid_origin_relative_capabilities_path_with_query() {
        let base = Url::parse("https://sub.example.com:8443/api/sub?token=abc").unwrap();
        let mut headers = HeaderMap::new();
        headers.insert(
            FRACTURE_CAPABILITIES_HEADER,
            HeaderValue::from_static("/_fracture/v1/capabilities/tkt-1?v=1"),
        );

        let resolved = resolve_capabilities_url(&base, &base, &headers)
            .expect("valid")
            .expect("present");
        assert_eq!(
            resolved.as_str(),
            "https://sub.example.com:8443/_fracture/v1/capabilities/tkt-1?v=1"
        );
    }

    #[test]
    fn rejects_duplicate_capabilities_header_and_http_origin() {
        let https_base = Url::parse("https://sub.example.com/api/sub").unwrap();
        let mut dup = HeaderMap::new();
        dup.append(FRACTURE_CAPABILITIES_HEADER, HeaderValue::from_static("/a"));
        dup.append(FRACTURE_CAPABILITIES_HEADER, HeaderValue::from_static("/b"));
        assert_eq!(
            resolve_capabilities_url(&https_base, &https_base, &dup),
            Err(DiscoveryError::DuplicateCapabilitiesHeader)
        );

        let http_base = Url::parse("http://sub.example.com/api/sub").unwrap();
        let mut ok_path = HeaderMap::new();
        ok_path.insert(
            FRACTURE_CAPABILITIES_HEADER,
            HeaderValue::from_static("/cap"),
        );
        assert_eq!(
            resolve_capabilities_url(&http_base, &http_base, &ok_path),
            Err(DiscoveryError::HttpsRequired)
        );
    }

    #[tokio::test]
    async fn first_get_sends_discovery_header_and_preserves_direct_when_header_absent() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let raw_body = b"  vless://uuid@example.com:443#direct-node\n";

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = socket.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
            assert!(
                req.contains("fracture-discovery: 1"),
                "expected Fracture-Discovery: 1 header in request: {req}"
            );
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                raw_body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            socket.write_all(raw_body).await.unwrap();
        });

        let url = format!("http://{addr}/sub");
        let outcome = fetch_with_discovery(&url, None).await.unwrap();
        server.await.unwrap();

        match outcome {
            DiscoveryFetchOutcome::DirectOnly { content } => {
                assert_eq!(content, String::from_utf8_lossy(raw_body));
            }
            other => panic!("expected DirectOnly, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn rejects_capabilities_header_over_plain_http() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let raw_body = b"vless://uuid@example.com:443#node";

        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let _ = socket.read(&mut buf).await.unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nFracture-Capabilities: /_fracture/v1/cap\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                raw_body.len()
            );
            socket.write_all(resp.as_bytes()).await.unwrap();
            socket.write_all(raw_body).await.unwrap();
        });

        let url = format!("http://{addr}/sub");
        let err = fetch_with_discovery(&url, None).await.unwrap_err();
        server.await.unwrap();
        assert_eq!(err, DiscoveryError::HttpsRequired);
    }

    #[test]
    fn second_get_409_and_410_retry_once_while_401_403_revoke_and_302_is_forbidden() {
        use reqwest::StatusCode;
        assert_eq!(
            classify_second_status(StatusCode::CONFLICT, 0),
            Ok(SecondStatusAction::RetryPair)
        );
        assert_eq!(
            classify_second_status(StatusCode::CONFLICT, 1),
            Err(DiscoveryError::HttpStatus(409))
        );
        assert_eq!(
            classify_second_status(StatusCode::GONE, 0),
            Ok(SecondStatusAction::RetryPair)
        );
        assert_eq!(
            classify_second_status(StatusCode::GONE, 1),
            Err(DiscoveryError::HttpStatus(410))
        );
        assert_eq!(
            classify_second_status(StatusCode::UNAUTHORIZED, 0),
            Err(DiscoveryError::Revoked(401))
        );
        assert_eq!(
            classify_second_status(StatusCode::FORBIDDEN, 0),
            Err(DiscoveryError::Revoked(403))
        );
        assert_eq!(
            classify_second_status(StatusCode::FOUND, 0),
            Err(DiscoveryError::RedirectForbidden)
        );
        assert_eq!(
            classify_second_status(StatusCode::OK, 0),
            Ok(SecondStatusAction::Proceed)
        );
    }

    #[tokio::test]
    async fn transport_errors_never_leak_subscription_token_or_ticket() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let secret_token = "SECRET_SUB_TOKEN_XYZ";
        let secret_url = format!("https://{addr}/sub/{secret_token}?foo=bar");
        let err = fetch_with_discovery(&secret_url, None).await.unwrap_err();
        let err_msg = err.to_string();
        assert!(!err_msg.contains(secret_token), "leaked token: {err_msg}");
        assert!(!err_msg.contains("foo=bar"), "leaked query: {err_msg}");
        assert!(
            !err_msg.contains(&addr.to_string()),
            "leaked addr: {err_msg}"
        );

        let ipc_msg = crate::mobile::subscription::format_discovery_error(&err);
        assert!(!ipc_msg.contains(secret_token), "leaked in IPC: {ipc_msg}");
        assert!(
            !ipc_msg.contains(&addr.to_string()),
            "leaked addr in IPC: {ipc_msg}"
        );

        // Exercise second GET error redaction explicitly via reqwest Client::get failure.
        let second_client = build_second_client().unwrap();
        let cap_ticket = "SECRET_CAP_TICKET_999";
        let cap_url = format!("https://{addr}/_fracture/v1/capabilities/{cap_ticket}");
        let req_err = second_client.get(cap_url).send().await.unwrap_err();
        let sanitized = DiscoveryError::Transport(sanitize_transport_error(&req_err).to_string());
        let cap_ipc = crate::mobile::subscription::format_discovery_error(&sanitized);
        assert!(!sanitized.to_string().contains(cap_ticket));
        assert!(!cap_ipc.contains(cap_ticket));
        assert!(!cap_ipc.contains(&addr.to_string()));
    }

    #[tokio::test]
    async fn legacy_redirect_without_capabilities_header_succeeds_as_direct_only() {
        let target_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target_listener.local_addr().unwrap();
        let redir_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let redir_addr = redir_listener.local_addr().unwrap();
        let raw_body = b"vless://uuid@example.com:443#legacy";

        let target_srv = tokio::spawn(async move {
            let (mut sock, _) = target_listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                raw_body.len()
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
            sock.write_all(raw_body).await.unwrap();
        });
        let redir_srv = tokio::spawn(async move {
            let (mut sock, _) = redir_listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            sock.write_all(resp.as_bytes()).await.unwrap();
        });

        let url = format!("http://{redir_addr}/legacy-sub");
        let outcome = fetch_with_discovery(&url, None).await.unwrap();
        redir_srv.await.unwrap();
        target_srv.await.unwrap();
        assert!(matches!(outcome, DiscoveryFetchOutcome::DirectOnly { .. }));
    }

    #[tokio::test]
    async fn shared_deadline_caps_combined_first_get_attempts_on_delay() {
        // Delayed chunked body exceeding shared total deadline fails with fixed timeout category.
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            let head = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nvless\r\n";
            sock.write_all(head.as_bytes()).await.unwrap();
            tokio::time::sleep(Duration::from_millis(400)).await;
        });

        let err = fetch_with_discovery_limits(
            &format!("http://{addr}/slow"),
            None,
            None,
            0,
            Duration::from_millis(120),
            MAX_SUBSCRIPTION_BYTES,
            MAX_MANIFEST_BYTES,
        )
        .await
        .unwrap_err();
        let _ = srv.await;
        assert_eq!(
            err,
            DiscoveryError::Transport("request timed out".to_string())
        );
    }

    #[tokio::test]
    async fn streaming_body_cap_rejects_oversized_chunked_first_get() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let srv = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            let chunk = "a".repeat(256);
            let msg = format!(
                "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{}\r\n{:x}\r\n{}\r\n0\r\n\r\n",
                chunk.len(),
                chunk,
                chunk.len(),
                chunk
            );
            let _ = sock.write_all(msg.as_bytes()).await;
        });

        let err = fetch_with_discovery_limits(
            &format!("http://{addr}/huge"),
            None,
            None,
            0,
            Duration::from_secs(5),
            300,
            MAX_MANIFEST_BYTES,
        )
        .await
        .unwrap_err();
        let _ = srv.await;
        assert_eq!(err, DiscoveryError::InvalidResponseFormat);
    }

    #[tokio::test]
    async fn cross_origin_redirect_403_does_not_classify_as_revoked() {
        // An http/https origin redirecting to a different origin that returns 403 must NOT
        // be treated as authoritative `DiscoveryError::Revoked(403)`.
        let target = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let target_addr = target.local_addr().unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin_addr = origin.local_addr().unwrap();

        let target_srv = tokio::spawn(async move {
            let (mut sock, _) = target.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
            let _ = sock.write_all(resp.as_bytes()).await;
        });
        let origin_srv = tokio::spawn(async move {
            let (mut sock, _) = origin.accept().await.unwrap();
            let mut buf = [0u8; 1024];
            let _ = sock.read(&mut buf).await.unwrap();
            let resp = format!(
                "HTTP/1.1 302 Found\r\nLocation: http://{target_addr}/denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
            let _ = sock.write_all(resp.as_bytes()).await;
        });

        let cfg_https = Url::parse("https://origin-a.example.invalid/sub").unwrap();
        let redir_https = Url::parse("https://origin-b.example.invalid/denied").unwrap();
        assert_eq!(
            classify_first_revocation(&cfg_https, &redir_https, 403),
            DiscoveryError::HttpStatus(403)
        );
        assert_eq!(
            classify_first_revocation(&cfg_https, &cfg_https, 403),
            DiscoveryError::Revoked(403)
        );

        let err = fetch_with_discovery(&format!("http://{origin_addr}/sub"), None)
            .await
            .unwrap_err();
        origin_srv.await.unwrap();
        target_srv.await.unwrap();
        assert_eq!(err, DiscoveryError::HttpStatus(403));
    }

    #[test]
    fn second_get_5xx_429_408_degrade_instead_of_aborting_subscription_refresh() {
        for status in [
            reqwest::StatusCode::REQUEST_TIMEOUT,
            reqwest::StatusCode::TOO_MANY_REQUESTS,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            reqwest::StatusCode::BAD_GATEWAY,
            reqwest::StatusCode::SERVICE_UNAVAILABLE,
        ] {
            assert_eq!(
                classify_second_status(status, 0).expect("transient status degrades"),
                SecondStatusAction::DegradeUnavailable
            );
        }
    }
}
