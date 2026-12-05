use std::{collections::VecDeque, future::ready};

use serde_json::Value;

use super::*;

const ORIGIN: &str = "https://subscriptions.example/profile";
const TICKET: &str = "/_fracture/v1/capabilities/ticket";
const NOW: i64 = 1_700_000_000;

fn subscription(body: &str, header: Option<&str>) -> Response {
    let mut headers = HeaderMap::new();
    if let Some(header) = header {
        headers.insert(FRACTURE_CAPABILITIES_HEADER, header.parse().unwrap());
    }
    Response {
        url: Url::parse(ORIGIN).unwrap(),
        status: StatusCode::OK,
        headers,
        body: body.as_bytes().to_vec(),
    }
}

fn companion(status: StatusCode, body: Vec<u8>) -> Response {
    Response {
        url: Url::parse(ORIGIN).unwrap().join(TICKET).unwrap(),
        status,
        headers: HeaderMap::new(),
        body,
    }
}

fn manifest(body: &str, revision: u64) -> Value {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap();
    let mut manifest = fixture["manifest_v1"].clone();
    manifest["subscription_digest"] = subscription_digest(body.as_bytes()).as_str().into();
    manifest["revision"] = revision.into();
    manifest["expires_at"] = (NOW + 60).into();
    manifest["profiles"][0]["transports"][0]["expires_at"] = (NOW + 60).into();
    manifest
}

fn manifest_response(manifest: Value) -> Response {
    companion(StatusCode::OK, serde_json::to_vec(&manifest).unwrap())
}

async fn scripted(
    previous: Option<&Announcement>,
    now: i64,
    steps: Vec<(RequestKind, Result<Response, ProxyError>)>,
) -> Result<Download, ProxyError> {
    let url = Url::parse(ORIGIN).unwrap();
    let mut steps = VecDeque::from(steps);
    let result = negotiate(&url, previous, now, |resolved, kind| {
        let (expected, response) = steps.pop_front().expect("unexpected request");
        assert!(kind == expected);
        assert_eq!(
            resolved,
            match kind {
                RequestKind::Subscription => url.clone(),
                RequestKind::Manifest => url.join(TICKET).unwrap(),
            }
        );
        ready(response)
    })
    .await;
    assert!(steps.is_empty());
    result
}

async fn accepted(body: &str, revision: u64) -> Announcement {
    scripted(
        None,
        NOW,
        vec![
            (
                RequestKind::Subscription,
                Ok(subscription(body, Some(TICKET))),
            ),
            (
                RequestKind::Manifest,
                Ok(manifest_response(manifest(body, revision))),
            ),
        ],
    )
    .await
    .unwrap()
    .announcement
    .unwrap()
}

#[tokio::test]
async fn manifest_is_usable_only_with_the_committed_source_and_body_digest() {
    let body = "verified subscription body";
    let announcement = accepted(body, 3).await;
    let source = SubscriptionSource::Url { url: ORIGIN.into() };
    let other_source = SubscriptionSource::Url {
        url: "https://subscriptions.example/other".into(),
    };
    let digest = subscription_digest(body.as_bytes());
    let other_digest = subscription_digest(b"new body");

    let matched = announcement.bound_manifest(&source, Some(&digest), NOW);

    assert_eq!(matched.unwrap().revision, 3);
    assert!(announcement.bound_manifest(&source, None, NOW).is_none());
    assert!(announcement
        .bound_manifest(&source, Some(&other_digest), NOW)
        .is_none());
    assert!(announcement
        .bound_manifest(&other_source, Some(&digest), NOW)
        .is_none());
    assert!(announcement
        .bound_manifest(&source, Some(&digest), NOW + 60)
        .is_none());
    assert!(inactive(Some(&announcement))
        .unwrap()
        .bound_manifest(&source, Some(&digest), NOW)
        .is_none());
}

#[tokio::test]
async fn legacy_subscription_has_no_companion_request_and_withdraws_previous_announcement() {
    let body = "legacy body";
    let previous = accepted(body, 3).await;

    let result = scripted(
        Some(&previous),
        NOW,
        vec![(RequestKind::Subscription, Ok(subscription(body, None)))],
    )
    .await
    .unwrap();

    assert_eq!(result.body, body);
    let entry = result.announcement.unwrap();
    assert!(!entry.available);
    assert_eq!(entry.revision, 3);
}

#[tokio::test]
async fn expired_ticket_refetches_both_responses_and_uses_the_new_bytes() {
    let current = "current body";
    let steps = vec![
        (
            RequestKind::Subscription,
            Ok(subscription("old", Some(TICKET))),
        ),
        (
            RequestKind::Manifest,
            Ok(companion(StatusCode::GONE, Vec::new())),
        ),
        (
            RequestKind::Subscription,
            Ok(subscription(current, Some(TICKET))),
        ),
        (
            RequestKind::Manifest,
            Ok(manifest_response(manifest(current, 5))),
        ),
    ];

    let result = scripted(None, NOW, steps).await.unwrap();

    assert_eq!(result.body, current);
    let entry = result.announcement.unwrap();
    assert!(entry.available);
    assert_eq!(entry.digest, subscription_digest(current.as_bytes()));
}

#[tokio::test]
async fn companion_timeout_preserves_only_the_current_unexpired_body_pair() {
    let body = "existing body";
    let previous = accepted(body, 6).await;

    for (content, now, expected_available) in [
        (body, NOW, true),
        ("replacement", NOW, false),
        (body, NOW + 60, false),
    ] {
        let steps = vec![
            (
                RequestKind::Subscription,
                Ok(subscription(content, Some(TICKET))),
            ),
            (
                RequestKind::Manifest,
                Err(fetch_error("transport", "timeout".into())),
            ),
        ];
        let result = scripted(Some(&previous), now, steps).await.unwrap();

        assert_eq!(result.body, content);
        assert_eq!(result.announcement.unwrap().available, expected_available);
    }
}

#[tokio::test]
async fn empty_manifest_keeps_revision_watermark_and_disables_earlier_binding() {
    let body = "same body";
    let earlier = accepted(body, 6).await;
    let mut withdrawn = manifest(body, 7);
    withdrawn["profiles"] = Value::Array(Vec::new());

    let current = scripted(
        Some(&earlier),
        NOW,
        vec![
            (
                RequestKind::Subscription,
                Ok(subscription(body, Some(TICKET))),
            ),
            (RequestKind::Manifest, Ok(manifest_response(withdrawn))),
        ],
    )
    .await
    .unwrap()
    .announcement
    .unwrap();
    let replay = scripted(
        Some(&current),
        NOW,
        vec![
            (
                RequestKind::Subscription,
                Ok(subscription(body, Some(TICKET))),
            ),
            (
                RequestKind::Manifest,
                Ok(manifest_response(manifest(body, 6))),
            ),
        ],
    )
    .await
    .unwrap()
    .announcement
    .unwrap();

    assert!(!replay.available);
    assert_eq!(replay.revision, 7);
}

#[tokio::test]
async fn authenticated_companion_refusal_signals_revocation() {
    let body = "authorized body";
    let previous = accepted(body, 6).await;
    let steps = vec![
        (
            RequestKind::Subscription,
            Ok(subscription(body, Some(TICKET))),
        ),
        (
            RequestKind::Manifest,
            Ok(companion(StatusCode::FORBIDDEN, Vec::new())),
        ),
    ];

    let result = scripted(Some(&previous), NOW, steps).await.unwrap();

    assert_eq!(result.body, body);
    assert!(result.withdraw);
    assert!(!result.announcement.unwrap().available);
}

#[tokio::test]
async fn discovery_header_on_cross_origin_legacy_response_is_ignored() {
    let body = "redirected legacy body";
    let mut first = subscription(body, Some(TICKET));
    first.url = Url::parse("https://mirror.example/profile").unwrap();

    let result = scripted(None, NOW, vec![(RequestKind::Subscription, Ok(first))])
        .await
        .unwrap();

    assert_eq!(result.body, body);
    assert!(result.announcement.is_none());
}

#[tokio::test]
async fn persisted_announcement_roundtrips_and_clears() {
    let dir = tempfile::tempdir().expect("tempdir");
    let body = "authorized body";
    let announcement = accepted(body, 9).await;
    let profiles = proxy_core::protocol::subscription_body::relay_profile_fingerprints(body);

    store::save(dir.path(), &announcement, &profiles).expect("save announcement");
    let (loaded, _committed) = store::load(dir.path()).expect("load announcement");
    assert_eq!(loaded.revision, 9);
    assert_eq!(loaded.digest, announcement.digest);
    assert_eq!(loaded.manifest, announcement.manifest);
    assert!(loaded.available);

    store::clear(dir.path());
    assert!(store::load(dir.path()).is_none());
}
