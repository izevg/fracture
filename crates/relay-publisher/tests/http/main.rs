use http_body_util::Full;
use hyper::body::{Bytes, Incoming};
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper::{Request, Response, StatusCode};
use hyper_util::rt::TokioIo;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::convert::Infallible;
use std::sync::atomic::{AtomicU16, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};
use tokio::{net::TcpListener, task::JoinHandle};

const TARGET: &str = "/sub/fixture";
const BODY: &[u8] = b"\nfixture subscription\r\n";

fn expected_digest(body: &[u8]) -> String {
    Sha256::digest(body)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

struct Fixture {
    origin: String,
    publisher: JoinHandle<Result<(), relay_publisher::Error>>,
    upstream: JoinHandle<()>,
    status: Arc<AtomicU16>,
    fetched: Arc<AtomicUsize>,
    changed: Arc<AtomicU16>,
}

impl Fixture {
    async fn start() -> Self {
        Self::start_with(BODY, 30, 120, vec![]).await
    }

    async fn start_with(
        body: impl Into<Bytes>,
        ticket_ttl: u64,
        remaining_lifetime: u64,
        mut profiles: Vec<serde_json::Value>,
    ) -> Self {
        let body = body.into();
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let upstream = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let expires_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + remaining_lifetime;
        for profile in &mut profiles {
            for transport in profile["transports"].as_array_mut().unwrap() {
                transport["expires_at"] = json!(expires_at);
            }
        }
        let config = json!({
            "listen": listener.local_addr().unwrap().to_string(),
            "upstream": upstream.local_addr().unwrap().to_string(),
            "origin_host": "fixture.example",
            "ticket_ttl_secs": ticket_ttl,
            "subscriptions": [{
                "subscriber_id": "fixture",
                "target": TARGET,
                "revision": 3,
                "expires_at": expires_at,
                "subscription_digest": expected_digest(&body),
                "profiles": profiles,
            }],
        });
        let config = serde_json::to_vec(&config).unwrap();
        relay_publisher::validate(&config, &[13; 32]).expect("publisher fixture configuration");
        let status = Arc::new(AtomicU16::new(200));
        let fetched = Arc::new(AtomicUsize::new(0));
        let changed = Arc::new(AtomicU16::new(0));
        let upstream_task = tokio::spawn({
            let (status, fetched, changed) = (status.clone(), fetched.clone(), changed.clone());
            async move {
                while let Ok((stream, _)) = upstream.accept().await {
                    let (status, fetched, changed) =
                        (status.clone(), fetched.clone(), changed.clone());
                    let body = body.clone();
                    tokio::spawn(async move {
                        let handle = service_fn(move |request: Request<Incoming>| {
                            assert_eq!(request.headers()["host"], "fixture.example");
                            assert_eq!(request.uri().path(), TARGET);
                            fetched.fetch_add(1, Ordering::Relaxed);
                            let status =
                                StatusCode::from_u16(status.load(Ordering::Relaxed)).unwrap();
                            let payload = if changed.load(Ordering::Relaxed) == 0 {
                                body.clone()
                            } else {
                                Bytes::from_static(b"changed")
                            };
                            async move {
                                Ok::<_, Infallible>(
                                    Response::builder()
                                        .status(status)
                                        .header("profile-title", "Fixture")
                                        .header("vary", "User-Agent")
                                        .header("fracture-capabilities", "/upstream-injected")
                                        .body(Full::new(payload))
                                        .unwrap(),
                                )
                            }
                        });
                        let _ = http1::Builder::new()
                            .serve_connection(TokioIo::new(stream), handle)
                            .await;
                    });
                }
            }
        });
        let publisher =
            tokio::spawn(async move { relay_publisher::serve(listener, &config, &[13; 32]).await });
        Self {
            origin,
            publisher,
            upstream: upstream_task,
            status,
            fetched,
            changed,
        }
    }

    async fn get(&self, path: &str, discovery: bool) -> reqwest::Response {
        let client = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut request = client.get(format!("{}{path}", self.origin));
        if discovery {
            request = request.header("fracture-discovery", "1");
        }
        request.send().await.unwrap()
    }

    async fn ticket(&self) -> String {
        self.get(TARGET, true).await.headers()["fracture-capabilities"]
            .to_str()
            .unwrap()
            .to_owned()
    }
}

fn binding(fixture: &serde_json::Value, node: &str, binding_id: &str) -> serde_json::Value {
    let mut profile = fixture["manifest_v1"]["profiles"][0].clone();
    let mut transport = profile["transports"][0].clone();
    transport["binding_id"] = json!(binding_id);
    profile["node_id"] = json!(node);
    profile["transports"] = json!([transport]);
    profile
}

fn shared_fixture() -> serde_json::Value {
    serde_json::from_str(include_str!(
        "../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap()
}

fn fixture_body(fixture: &serde_json::Value) -> String {
    fixture["raw_subscription_body"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn panel_outbound(fixture: &serde_json::Value) -> serde_json::Value {
    let mut outbound: serde_json::Value =
        serde_json::from_str(fixture["canonical_outbound_json"].as_str().unwrap()).unwrap();
    let target = &outbound["settings"]["vnext"][0];
    outbound["settings"] = json!({
        "address": target["address"],
        "port": target["port"],
        "id": target["users"][0]["id"],
        "encryption": target["users"][0]["encryption"],
    });
    outbound
}

#[tokio::test]
async fn publisher_matches_the_shared_profile_vector_and_repeats_the_same_revision_bytes() {
    let shared = shared_fixture();
    let mut wrong_digest = binding(&shared, "relay-node-b", "vk-node-b");
    wrong_digest["outbound_digest"] = json!("0".repeat(64));
    let fixture = Fixture::start_with(
        fixture_body(&shared),
        30,
        120,
        vec![binding(&shared, "relay-node-a", "vk-node-a"), wrong_digest],
    )
    .await;
    let first_ticket = fixture.ticket().await;
    let second_ticket = fixture.ticket().await;

    let first = fixture
        .get(&first_ticket, false)
        .await
        .bytes()
        .await
        .unwrap();
    let second = fixture
        .get(&second_ticket, false)
        .await
        .bytes()
        .await
        .unwrap();

    assert_ne!(first_ticket, second_ticket);
    assert_eq!(first, second);
    let manifest: serde_json::Value = serde_json::from_slice(&first).unwrap();
    assert_eq!(
        manifest["subscription_digest"],
        shared["subscription_digest"]
    );
    assert_eq!(manifest["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(manifest["profiles"][0]["node_id"], "relay-node-a");
    assert_eq!(
        manifest["profiles"][0]["transports"][0]["binding_id"],
        "vk-node-a"
    );
}

#[tokio::test]
async fn ambiguous_node_mapping_excludes_the_profile() {
    let shared = shared_fixture();
    let fixture = Fixture::start_with(
        fixture_body(&shared),
        30,
        120,
        vec![
            binding(&shared, "relay-node-a", "vk-node-a"),
            binding(&shared, "relay-node-b", "vk-node-b"),
        ],
    )
    .await;
    let ticket = fixture.ticket().await;

    let manifest = fixture.get(&ticket, false).await.bytes().await.unwrap();

    let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest["profiles"], json!([]));
}

#[tokio::test]
async fn source_settings_discarded_by_normalization_cannot_become_eligible() {
    let shared = shared_fixture();
    let raw = fixture_body(&shared);
    let (link, fragment) = raw.split_once('#').unwrap();
    let unsafe_source = format!("{link}&downloadSettings=unexpected#{fragment}");
    let fixture = Fixture::start_with(
        unsafe_source,
        30,
        120,
        vec![binding(&shared, "relay-node-a", "vk-node-a")],
    )
    .await;
    let ticket = fixture.ticket().await;

    let manifest = fixture.get(&ticket, false).await.bytes().await.unwrap();

    let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest["profiles"], json!([]));
}

#[tokio::test]
async fn legacy_request_preserves_the_shared_subscription_with_relays_configured() {
    let shared = shared_fixture();
    let body = fixture_body(&shared);
    let profile = shared["manifest_v1"]["profiles"][0].clone();
    let fixture = Fixture::start_with(body.clone(), 30, 120, vec![profile]).await;

    let legacy = fixture.get(TARGET, false).await;

    assert_eq!(legacy.status(), StatusCode::OK);
    assert!(!legacy.headers().contains_key("fracture-capabilities"));
    assert_eq!(legacy.bytes().await.unwrap().as_ref(), body.as_bytes());
}

#[tokio::test]
async fn shared_wire_fixture_survives_a_live_http_exchange() {
    let shared = shared_fixture();
    let profile = shared["manifest_v1"]["profiles"][0].clone();
    let fixture = Fixture::start_with(fixture_body(&shared), 30, 120, vec![profile]).await;
    let ticket = fixture.ticket().await;

    let manifest = fixture.get(&ticket, false).await;

    assert_eq!(manifest.status(), StatusCode::OK);
    let manifest = manifest.bytes().await.unwrap();

    let parsed = proxy_core::relay::parse_manifest_v1(&manifest).unwrap();
    assert_eq!(
        parsed.manifest.subscription_digest.as_str(),
        shared["subscription_digest"].as_str().unwrap()
    );
    assert_eq!(parsed.manifest.profiles.len(), 1);
    assert_eq!(
        parsed.manifest.profiles[0].profile_identity.as_str(),
        shared["profile_identity"].as_str().unwrap()
    );
    let transports = &parsed.manifest.profiles[0].transports;
    assert_eq!(transports.len(), 2);
    assert_eq!(
        transports[0].provider,
        proxy_core::relay::RelayProvider::VkTurn
    );
    assert_eq!(
        transports[1].provider,
        proxy_core::relay::RelayProvider::TelemostSfu
    );
    assert!(transports
        .iter()
        .all(|transport| transport.expires_at == parsed.manifest.expires_at));
    assert!(parsed.skipped_bindings.is_empty());
}

async fn fixture_with_vk_turn_requisites() -> (Fixture, String) {
    let shared = shared_fixture();
    let body = fixture_body(&shared);
    let mut profile = shared["manifest_v1"]["profiles"][0].clone();
    let vk = &mut profile["transports"][0];
    vk["wire_version"] = json!(2);
    vk["parameters"]["turn_credentials"] = json!({
        "address": "turn.example.invalid:3478",
        "username": "fixture-user",
        "password": "fixture-password",
        "expires_at": SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 180,
    });
    let fixture = Fixture::start_with(body.clone(), 30, 120, vec![profile]).await;
    (fixture, body)
}

#[tokio::test]
async fn legacy_request_does_not_expose_vk_turn_requisites() {
    let (fixture, body) = fixture_with_vk_turn_requisites().await;

    let legacy = fixture.get(TARGET, false).await;

    assert_eq!(legacy.status(), StatusCode::OK);
    assert!(!legacy.headers().contains_key("fracture-capabilities"));
    assert_eq!(legacy.bytes().await.unwrap().as_ref(), body.as_bytes());
}

#[tokio::test]
async fn authorized_companion_publishes_vk_turn_requisites_without_caching() {
    let (fixture, _) = fixture_with_vk_turn_requisites().await;
    let ticket = fixture.ticket().await;

    let companion = fixture.get(&ticket, false).await;

    assert_eq!(companion.status(), StatusCode::OK);
    assert_eq!(companion.headers()["cache-control"], "private, no-store");
    let envelope: serde_json::Value =
        serde_json::from_slice(&companion.bytes().await.unwrap()).unwrap();
    let transports = &envelope["profiles"][0]["transports"];
    assert_eq!(transports[0]["wire_version"], 2);
    assert_eq!(
        transports[0]["parameters"]["turn_credentials"]["username"],
        "fixture-user"
    );
    assert_eq!(transports[1]["provider"], "telemost_sfu");
}

#[tokio::test]
async fn revoked_companion_access_does_not_expose_vk_turn_requisites() {
    let (fixture, _) = fixture_with_vk_turn_requisites().await;
    let ticket = fixture.ticket().await;
    fixture.status.store(403, Ordering::Relaxed);

    let revoked = fixture.get(&ticket, false).await;

    assert_eq!(revoked.status(), StatusCode::FORBIDDEN);
    assert!(revoked.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn raw_panel_subscription_can_publish_the_canonical_match() {
    let shared = shared_fixture();
    let raw = json!([{"outbounds": [panel_outbound(&shared)]}]).to_string();
    let fixture = Fixture::start_with(
        raw,
        30,
        120,
        vec![binding(&shared, "relay-node-a", "vk-node-a")],
    )
    .await;
    let ticket = fixture.ticket().await;

    let manifest = fixture.get(&ticket, false).await.bytes().await.unwrap();

    let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest["profiles"].as_array().unwrap().len(), 1);
    assert_eq!(
        manifest["profiles"][0]["outbound_digest"],
        shared["outbound_digest"]
    );
}

#[tokio::test]
async fn conflicting_raw_panel_alias_disqualifies_the_normalized_pair() {
    let shared = shared_fixture();
    let valid = panel_outbound(&shared);
    let mut rejected = valid.clone();
    rejected["streamSettings"]["xhttpSettings"]["downloadSettings"] = json!({});
    let raw = json!([{"outbounds": [valid]}, {"outbounds": [rejected]}]).to_string();
    let fixture = Fixture::start_with(
        raw,
        30,
        120,
        vec![binding(&shared, "relay-node-a", "vk-node-a")],
    )
    .await;
    let ticket = fixture.ticket().await;

    let manifest = fixture.get(&ticket, false).await.bytes().await.unwrap();

    let manifest: serde_json::Value = serde_json::from_slice(&manifest).unwrap();
    assert_eq!(manifest["profiles"], json!([]));
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.publisher.abort();
        self.upstream.abort();
    }
}

#[tokio::test]
async fn discovery_preserves_subscription_bytes_and_publishes_a_relative_ticket() {
    let fixture = Fixture::start().await;

    let response = fixture.get(TARGET, true).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["profile-title"], "Fixture");
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let vary: Vec<_> = response.headers().get_all("vary").iter().collect();
    assert_eq!(vary, ["User-Agent", "Fracture-Discovery"]);
    let capabilities = response.headers()["fracture-capabilities"]
        .to_str()
        .unwrap();
    assert!(capabilities.starts_with("/_fracture/v1/capabilities/"));
    assert_eq!(response.bytes().await.unwrap(), BODY);
}

#[tokio::test]
async fn companion_publishes_a_manifest_for_the_rechecked_subscription() {
    let fixture = Fixture::start().await;
    let ticket = fixture.ticket().await;

    let response = fixture.get(&ticket, false).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    let manifest: serde_json::Value =
        serde_json::from_slice(&response.bytes().await.unwrap()).unwrap();
    assert_eq!(manifest["schema_version"], 1);
    assert_eq!(manifest["revision"], 3);
    assert_eq!(manifest["subscription_digest"], expected_digest(BODY));
    assert_eq!(manifest["profiles"], json!([]));
    assert_eq!(fixture.fetched.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn legacy_request_preserves_body_and_ignores_upstream_capability_header() {
    let fixture = Fixture::start().await;

    let response = fixture.get(TARGET, false).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["profile-title"], "Fixture");
    assert!(!response.headers().contains_key("fracture-capabilities"));
    assert_eq!(response.bytes().await.unwrap(), BODY);
}

#[tokio::test]
async fn ticket_fetch_rechecks_rights_and_reports_revocation() {
    let fixture = Fixture::start().await;
    let ticket = fixture.ticket().await;
    fixture.status.store(404, Ordering::Relaxed);

    let response = fixture.get(&ticket, false).await;

    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    assert_eq!(response.headers()["cache-control"], "private, no-store");
    assert!(response.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn ticket_fetch_rejects_changed_subscription_bytes() {
    let fixture = Fixture::start().await;
    let ticket = fixture.ticket().await;
    fixture.changed.store(1, Ordering::Relaxed);

    let response = fixture.get(&ticket, false).await;

    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(response.bytes().await.unwrap().is_empty());
}

#[tokio::test]
async fn expired_ticket_stops_before_forwarding_the_second_request() {
    let fixture = Fixture::start_with(BODY, 1, 120, vec![]).await;
    let ticket = fixture.ticket().await;
    tokio::time::sleep(std::time::Duration::from_millis(1100)).await;

    let response = fixture.get(&ticket, false).await;

    assert_eq!(response.status(), StatusCode::GONE);
    assert_eq!(fixture.fetched.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn overlong_manifest_lifetime_keeps_first_get_legacy_compatible() {
    let fixture = Fixture::start_with(BODY, 30, 86_500, vec![]).await;

    let response = fixture.get(TARGET, true).await;

    assert_eq!(response.status(), StatusCode::OK);
    assert!(!response.headers().contains_key("fracture-capabilities"));
    assert_eq!(response.bytes().await.unwrap(), BODY);
}

#[tokio::test]
async fn an_unconfigured_target_never_reaches_upstream() {
    let fixture = Fixture::start().await;

    let response = fixture.get("/internal", true).await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(fixture.fetched.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn an_unknown_ticket_never_reaches_upstream() {
    let fixture = Fixture::start().await;

    let response = fixture
        .get("/_fracture/v1/capabilities/unknown", false)
        .await;

    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    assert_eq!(fixture.fetched.load(Ordering::Relaxed), 0);
}
