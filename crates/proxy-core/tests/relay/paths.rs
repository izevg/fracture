use proxy_core::relay::{
    apply_path, canonical_outbound_from_link, match_profile_bindings, outbound_digest,
    parse_manifest_v1, plan_relay_paths, profile_fingerprint_from_link, Digest256, ManifestV1,
    MatchedProfile, PreparedRelay, ProfileFingerprint, PublisherId, RelayEligibility, RelayError,
    RelayPath, RelayProvider, TransportPolicy, MAX_MANIFEST_TTL_SECS,
};
use serde_json::{json, Value};

use super::fixture;

struct SubscriptionFixture {
    body: String,
    manifest: ManifestV1,
    profile: ProfileFingerprint,
    now: i64,
}

impl SubscriptionFixture {
    fn new() -> Self {
        let shared = fixture();
        let body = shared["raw_subscription_body"].as_str().unwrap().to_owned();
        let manifest = parse_manifest_v1(&serde_json::to_vec(&shared["manifest_v1"]).unwrap())
            .unwrap()
            .manifest;
        let profile = profile_fingerprint_from_link(body.trim()).unwrap();
        let now = shared["now_unix"].as_i64().unwrap();

        Self {
            body,
            manifest,
            profile,
            now,
        }
    }

    fn match_profile(&self) -> Result<Option<MatchedProfile>, RelayError> {
        match_profile_bindings(
            &self.manifest,
            self.body.as_bytes(),
            &self.profile.profile_identity,
            &self.profile.outbound_digest,
            self.now,
        )
    }

    fn outbound_with_interface(&self) -> Value {
        let mut outbound = canonical_outbound_from_link(self.body.trim()).unwrap();
        outbound["tag"] = json!("proxy-xhttp-1");
        outbound["streamSettings"]["sockopt"] =
            json!({ "interface": "en0", "tcpKeepAliveIdle": 30 });
        outbound
    }
}

#[test]
fn matcher_returns_the_bound_profile_and_advertised_transports_in_order() {
    let fixture = SubscriptionFixture::new();

    let matched = fixture.match_profile().unwrap().expect("matching profile");

    assert_eq!(matched.node_id.as_str(), "subscription-node");
    let transports: Vec<_> = matched
        .transports
        .iter()
        .map(|binding| (binding.binding_id.as_str(), binding.provider))
        .collect();
    assert_eq!(
        transports,
        [
            ("vk-example-vps-xhttp-01", RelayProvider::VkTurn),
            ("tm-example-vps-xhttp-02", RelayProvider::TelemostSfu),
        ]
    );
}

#[test]
fn auto_tries_direct_before_the_advertised_relay_bindings() {
    let fixture = SubscriptionFixture::new();
    let matched = fixture.match_profile().unwrap().expect("matching profile");
    let vk = PublisherId::parse("vk-example-vps-xhttp-01").unwrap();
    let telemost = PublisherId::parse("tm-example-vps-xhttp-02").unwrap();

    let paths = plan_relay_paths(
        &TransportPolicy::default(),
        Some(&matched),
        &fixture.profile.relay_eligibility,
    )
    .unwrap();

    assert_eq!(
        paths,
        [
            RelayPath::Direct,
            RelayPath::Relay { binding_id: vk },
            RelayPath::Relay {
                binding_id: telemost,
            },
        ]
    );
}

#[test]
fn matcher_rejects_a_different_subscription_body() {
    let mut fixture = SubscriptionFixture::new();
    fixture.body = "tampered-body".into();

    let matched = fixture.match_profile();

    assert_eq!(matched, Err(RelayError::SubscriptionDigestMismatch));
}

#[test]
fn matcher_rejects_the_manifest_at_its_expiry() {
    let mut fixture = SubscriptionFixture::new();
    fixture.now = fixture.manifest.expires_at;

    let matched = fixture.match_profile();

    assert_eq!(
        matched,
        Err(RelayError::ManifestExpired {
            expires_at: fixture.now,
            now_unix: fixture.now,
        })
    );
}

#[test]
fn matcher_rejects_the_same_profile_advertised_by_two_nodes() {
    let mut fixture = SubscriptionFixture::new();
    let mut second = fixture.manifest.profiles[0].clone();
    second.node_id = PublisherId::parse("relay-node").unwrap();
    second.transports.clear();
    fixture.manifest.profiles.push(second);

    let matched = fixture.match_profile();

    assert_eq!(matched, Err(RelayError::AmbiguousProfileMatch { count: 2 }));
}

#[test]
fn require_reports_a_missing_binding() {
    let policy = TransportPolicy::Require {
        binding_id: PublisherId::parse("nonexistent-binding").unwrap(),
    };

    let paths = plan_relay_paths(&policy, None, &RelayEligibility::Eligible);

    assert_eq!(
        paths,
        Err(RelayError::MissingRequiredBinding {
            binding_id: "nonexistent-binding".into(),
        })
    );
}

#[test]
fn matcher_accepts_the_maximum_manifest_lifetime() {
    let mut fixture = SubscriptionFixture::new();
    fixture.manifest.expires_at = fixture.now + MAX_MANIFEST_TTL_SECS;

    let matched = fixture.match_profile().unwrap().expect("matching profile");

    assert_eq!(matched.transports.len(), 2);
}

#[test]
fn matcher_rejects_a_manifest_over_the_maximum_lifetime() {
    let mut fixture = SubscriptionFixture::new();
    let expires_at = fixture.now + MAX_MANIFEST_TTL_SECS + 1;
    fixture.manifest.expires_at = expires_at;

    let matched = fixture.match_profile();

    assert_eq!(
        matched,
        Err(RelayError::ManifestExpiryExceedsMaxTtl {
            expires_at,
            now_unix: fixture.now,
            max_ttl_secs: MAX_MANIFEST_TTL_SECS,
        })
    );
}

#[test]
fn matcher_clamps_only_bindings_that_outlive_the_manifest() {
    let mut fixture = SubscriptionFixture::new();
    fixture.manifest.expires_at = fixture.now + 3600;
    fixture.manifest.profiles[0].transports[0].expires_at = fixture.now + 7200;
    fixture.manifest.profiles[0].transports[1].expires_at = fixture.now + 1800;

    let matched = fixture.match_profile().unwrap().expect("matching profile");

    assert_eq!(matched.transports[0].expires_at, fixture.now + 3600);
    assert_eq!(matched.transports[1].expires_at, fixture.now + 1800);
}

#[test]
fn direct_path_preserves_the_entire_outbound() {
    let fixture = SubscriptionFixture::new();
    let outbound = fixture.outbound_with_interface();

    let direct = apply_path(
        &outbound,
        &fixture.profile.profile_identity,
        &RelayPath::Direct,
        None,
    )
    .unwrap();

    assert_eq!(direct, outbound);
}

#[test]
fn relay_path_changes_only_the_socket_destination_and_interface() {
    let fixture = SubscriptionFixture::new();
    let outbound = fixture.outbound_with_interface();
    let path = RelayPath::Relay {
        binding_id: PublisherId::parse("tm-example-vps-xhttp-02").unwrap(),
    };
    let prepared = PreparedRelay {
        generation: 3,
        lease_id: "lease-001".into(),
        loopback_port: 41234,
        physical_endpoints: vec!["203.0.113.10:26000".into()],
    };
    let mut expected = outbound.clone();
    expected["settings"]["vnext"][0]["address"] = json!("127.0.0.1");
    expected["settings"]["vnext"][0]["port"] = json!(41234);
    expected["streamSettings"]["sockopt"] = json!({ "tcpKeepAliveIdle": 30 });

    let relay = apply_path(
        &outbound,
        &fixture.profile.profile_identity,
        &path,
        Some(&prepared),
    )
    .expect("loopback patch");

    assert_eq!(relay, expected);
}

#[test]
fn outbound_digest_ignores_the_runtime_tag() {
    let shared = fixture();
    let link = shared["raw_subscription_body"].as_str().unwrap().trim();
    let mut outbound = canonical_outbound_from_link(link).unwrap();
    outbound["tag"] = json!("proxy-xhttp-99");
    let expected = Digest256::parse(shared["outbound_digest"].as_str().unwrap()).unwrap();

    let digest = outbound_digest(&outbound).unwrap();

    assert_eq!(digest, expected);
}
