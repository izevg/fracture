//! Mobile-local subscription URL fetch and source resolution (no proxy-service IPC).

#[cfg(any(target_os = "android", target_os = "ios"))]
use crate::mobile::discovery::http::{fetch_with_discovery_checked, DiscoveryFetchOutcome};
use crate::mobile::discovery::{DiscoveryError, RevisionWatermark, StoredRelayManifest};

#[derive(Debug, Clone, PartialEq, Eq)]
enum SubscriptionInput {
    Body(String),
    Url(String),
}

/// Result of resolving a mobile subscription input with optional discovery manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedMobileSubscription {
    pub content: String,
    pub source_kind: &'static str,
    pub manifest: Option<StoredRelayManifest>,
}

fn is_blank(value: Option<&str>) -> bool {
    value.map(|s| s.trim().is_empty()).unwrap_or(true)
}

/// Validates mutually exclusive body/url inputs without network I/O.
fn validate_subscription_inputs(
    subscription_body: Option<&str>,
    subscription_url: Option<&str>,
) -> Result<SubscriptionInput, String> {
    let body_blank = is_blank(subscription_body);
    let url_blank = is_blank(subscription_url);

    if body_blank && url_blank {
        return Err("Provide subscription body or URL".to_string());
    }

    if !body_blank && !url_blank {
        return Err("Provide either subscription body or URL, not both".to_string());
    }

    if !body_blank {
        let body = subscription_body
            .expect("body checked non-blank")
            .trim()
            .to_string();
        return Ok(SubscriptionInput::Body(body));
    }

    let url = subscription_url
        .expect("url checked non-blank")
        .trim()
        .to_string();
    if url.is_empty() {
        return Err("Subscription URL must not be empty".to_string());
    }

    Ok(SubscriptionInput::Url(url))
}

/// Resolves subscription content from body or URL (fetches URL on mobile targets).
pub async fn resolve_subscription_content(
    subscription_body: Option<String>,
    subscription_url: Option<String>,
) -> Result<(String, &'static str), String> {
    let resolved = resolve_subscription_with_discovery(subscription_body, subscription_url, None)
        .await
        .map_err(|err| format_discovery_error(&err))?;
    Ok((resolved.content, resolved.source_kind))
}

/// Resolves subscription content plus optional two-GET discovery manifest.
pub async fn resolve_subscription_with_discovery(
    subscription_body: Option<String>,
    subscription_url: Option<String>,
    stored_manifest: Option<&StoredRelayManifest>,
) -> Result<ResolvedMobileSubscription, DiscoveryError> {
    resolve_subscription_with_discovery_checked(
        subscription_body,
        subscription_url,
        stored_manifest,
        None,
        0,
    )
    .await
}

pub async fn resolve_subscription_with_discovery_checked(
    subscription_body: Option<String>,
    subscription_url: Option<String>,
    stored_manifest: Option<&StoredRelayManifest>,
    watermark: Option<&RevisionWatermark>,
    watermark_clock_unix: i64,
) -> Result<ResolvedMobileSubscription, DiscoveryError> {
    match validate_subscription_inputs(subscription_body.as_deref(), subscription_url.as_deref())
        .map_err(DiscoveryError::Storage)?
    {
        SubscriptionInput::Body(content) => Ok(ResolvedMobileSubscription {
            content,
            source_kind: "body",
            manifest: None,
        }),
        SubscriptionInput::Url(url) => {
            fetch_subscription_with_discovery_checked(
                &url,
                stored_manifest,
                watermark,
                watermark_clock_unix,
            )
            .await
        }
    }
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub async fn fetch_subscription_with_discovery(
    url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
) -> Result<ResolvedMobileSubscription, DiscoveryError> {
    fetch_subscription_with_discovery_checked(url, stored_manifest, None, 0).await
}

#[cfg(any(target_os = "android", target_os = "ios"))]
pub async fn fetch_subscription_with_discovery_checked(
    url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
    watermark: Option<&RevisionWatermark>,
    watermark_clock_unix: i64,
) -> Result<ResolvedMobileSubscription, DiscoveryError> {
    let url = url.trim();
    if url.is_empty() {
        return Err(DiscoveryError::Relay(
            proxy_core::relay::RelayError::InvalidSubscriptionOrigin(
                "Subscription URL must not be empty",
            ),
        ));
    }

    match fetch_with_discovery_checked(url, stored_manifest, watermark, watermark_clock_unix)
        .await?
    {
        DiscoveryFetchOutcome::DirectOnly { content } => Ok(ResolvedMobileSubscription {
            content,
            source_kind: "url",
            manifest: None,
        }),
        DiscoveryFetchOutcome::WithManifest {
            content,
            stored_manifest,
        } => Ok(ResolvedMobileSubscription {
            content,
            source_kind: "url",
            manifest: Some(stored_manifest),
        }),
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub async fn fetch_subscription_with_discovery(
    url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
) -> Result<ResolvedMobileSubscription, DiscoveryError> {
    fetch_subscription_with_discovery_checked(url, stored_manifest, None, 0).await
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
pub async fn fetch_subscription_with_discovery_checked(
    url: &str,
    stored_manifest: Option<&StoredRelayManifest>,
    watermark: Option<&RevisionWatermark>,
    watermark_clock_unix: i64,
) -> Result<ResolvedMobileSubscription, DiscoveryError> {
    let _ = (url, stored_manifest, watermark, watermark_clock_unix);
    Err(DiscoveryError::Transport(
        "Subscription URL fetch is only available on Android and iOS".to_string(),
    ))
}

/// Formats a discovery/HTTP error without ever leaking URL path, capabilities header, or body.
#[must_use]
pub fn format_discovery_error(err: &DiscoveryError) -> String {
    use proxy_core::relay::RelayError;
    match err {
        DiscoveryError::Revoked(status) => {
            format!("Subscription access revoked (HTTP {status})")
        }
        DiscoveryError::HttpStatus(status) => {
            format!("Failed to download subscription (HTTP {status})")
        }
        DiscoveryError::RedirectForbidden => {
            "Subscription capabilities response attempted a forbidden redirect".to_string()
        }
        DiscoveryError::HttpsRequired => {
            "Subscription capabilities discovery requires HTTPS".to_string()
        }
        DiscoveryError::DuplicateCapabilitiesHeader
        | DiscoveryError::Relay(RelayError::InvalidCapabilitiesUrl(_)) => {
            "Subscription server returned an invalid capabilities header".to_string()
        }
        DiscoveryError::Relay(RelayError::SubscriptionDigestMismatch) => {
            "Subscription manifest digest did not match subscription content".to_string()
        }
        DiscoveryError::Relay(RelayError::ManifestExpired { .. }) => {
            "Subscription relay manifest has expired".to_string()
        }
        DiscoveryError::Relay(
            RelayError::RevisionRollback { .. } | RelayError::RevisionBytesMismatch { .. },
        ) => "Subscription relay manifest failed revision integrity check".to_string(),
        DiscoveryError::Relay(_) => "Subscription relay manifest failed validation".to_string(),
        DiscoveryError::InvalidResponseFormat => {
            "Failed to read subscription response format".to_string()
        }
        DiscoveryError::Transport(detail) => format!("Failed to download subscription: {detail}"),
        DiscoveryError::Storage(_) => "Subscription relay storage operation failed".to_string(),
    }
}

pub async fn fetch_subscription_url(url: &str) -> Result<String, String> {
    fetch_subscription_with_discovery(url, None)
        .await
        .map(|resolved| resolved.content)
        .map_err(|err| format_discovery_error(&err))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_rejects_empty_both() {
        let error = validate_subscription_inputs(None, None).expect_err("expected error");
        assert_eq!(error, "Provide subscription body or URL");

        let error =
            validate_subscription_inputs(Some("  "), Some("  ")).expect_err("expected error");
        assert_eq!(error, "Provide subscription body or URL");
    }

    #[test]
    fn resolve_rejects_both_provided() {
        let error = validate_subscription_inputs(Some("body"), Some("https://example.com/sub"))
            .expect_err("expected error");
        assert_eq!(error, "Provide either subscription body or URL, not both");
    }

    #[test]
    fn resolve_accepts_body_only() {
        let input = validate_subscription_inputs(Some("vless://uuid@example.com:443#test"), None)
            .expect("body only should succeed");
        assert_eq!(
            input,
            SubscriptionInput::Body("vless://uuid@example.com:443#test".to_string())
        );
    }

    #[test]
    fn resolve_accepts_url_only() {
        let input = validate_subscription_inputs(None, Some("  https://example.com/sub  "))
            .expect("url only should succeed");
        assert_eq!(
            input,
            SubscriptionInput::Url("https://example.com/sub".to_string())
        );
    }

    #[tokio::test]
    async fn resolve_subscription_content_body_only() {
        let (content, source_kind) = resolve_subscription_content(
            Some("vless://uuid@example.com:443#test".to_string()),
            None,
        )
        .await
        .expect("body resolve");
        assert_eq!(source_kind, "body");
        assert!(content.contains("vless://"));
    }
}
