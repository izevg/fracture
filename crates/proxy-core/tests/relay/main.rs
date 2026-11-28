//! Contract, golden, and negative tests for `proxy_core::relay` (wl-bypass v1).

use base64::Engine as _;
use serde_json::{json, Value};

use proxy_core::relay::{
    canonical_outbound_from_link, canonicalize_json_rfc8785, inspect_raw_panel_json_eligibility,
    inspect_raw_vless_eligibility, parse_manifest_v1, profile_fingerprint_from_link,
    subscription_digest, validate_capabilities_url, validate_revision_transition, IneligibleReason,
    ProviderParameters, RelayEligibility, RelayError, RelayProvider, SkippedBindingReason,
    ML_KEM_768_ENCAPSULATION_KEY_LEN,
};

mod paths;

const FIXTURE_JSON: &str = include_str!("fixture_v1.json");

fn fixture() -> Value {
    serde_json::from_str(FIXTURE_JSON).expect("fixture_v1.json must be valid JSON")
}

#[test]
fn accepts_the_3x_ui_reality_mlkem_hint_without_changing_the_bound_outbound() {
    let f = fixture();
    let link = f["raw_subscription_body"].as_str().unwrap().trim();
    let (uri, name) = link.split_once('#').unwrap();
    let with_hint = format!("{uri}&support-x25519mlkem768=true#{name}");
    let disabled_hint = format!("{uri}&support-x25519mlkem768=false#{name}");

    let baseline = profile_fingerprint_from_link(link).unwrap();
    let hinted = profile_fingerprint_from_link(&with_hint).unwrap();

    assert_eq!(hinted, baseline);
    assert!(!inspect_raw_vless_eligibility(&disabled_hint).is_eligible());
}

#[test]
fn subscription_digest_hashes_the_exact_shared_fixture_bytes() {
    let f = fixture();
    let raw_body = f["raw_subscription_body"].as_str().unwrap();
    let expected_digest = f["subscription_digest"].as_str().unwrap();

    let original = subscription_digest(raw_body.as_bytes());
    let trimmed = subscription_digest(raw_body.trim().as_bytes());

    assert_eq!(original.as_str(), expected_digest);
    assert_ne!(trimmed.as_str(), expected_digest);
}

#[test]
fn shared_link_matches_the_canonical_outbound_and_profile_fingerprint() {
    let f = fixture();
    let link = f["raw_subscription_body"].as_str().unwrap().trim();
    let outbound = canonical_outbound_from_link(link).expect("canonical outbound");

    let canonical_json = canonicalize_json_rfc8785(&outbound).expect("RFC 8785 JCS");
    let fingerprint = profile_fingerprint_from_link(link).expect("fingerprint");

    assert_eq!(
        canonical_json,
        f["canonical_outbound_json"].as_str().unwrap()
    );
    assert_eq!(
        fingerprint.profile_identity.as_str(),
        f["profile_identity"].as_str().unwrap()
    );
    assert_eq!(
        fingerprint.outbound_digest.as_str(),
        f["outbound_digest"].as_str().unwrap()
    );
    assert_eq!(fingerprint.relay_eligibility, RelayEligibility::Eligible);
}

#[test]
fn shared_manifest_decodes_without_skipping_any_binding() {
    let f = fixture();
    let manifest_bytes = serde_json::to_vec(&f["manifest_v1"]).unwrap();

    let parsed = parse_manifest_v1(&manifest_bytes).expect("valid fixture manifest");

    assert!(parsed.skipped_bindings.is_empty());
    assert_eq!(parsed.manifest.revision, 7);
    assert_eq!(parsed.manifest.profiles.len(), 1);
}

#[test]
fn capabilities_url_enforces_https_same_origin_and_forbids_authority_tricks() {
    let f = fixture();
    let sub_url = f["subscription_url"].as_str().unwrap();
    let valid_hdr = f["capabilities_header_valid"].as_str().unwrap();

    let resolved = validate_capabilities_url(sub_url, valid_hdr).expect("valid capabilities URL");
    assert_eq!(
        resolved.as_str(),
        "https://sub.example.invalid/v1/capabilities?ticket=opaque-short-lived-ticket"
    );

    // Non-HTTPS subscription origin rejected.
    assert!(matches!(
        validate_capabilities_url("http://sub.example.invalid/sub/tok", valid_hdr),
        Err(RelayError::InvalidSubscriptionOrigin(_))
    ));

    // Forbidden capabilities header forms.
    for bad in [
        "",
        "v1/capabilities",
        "//evil.example.invalid/v1/capabilities",
        "https://sub.example.invalid/v1/capabilities",
        "/v1/capabilities#frag",
        "/v1\\evil",
        "/v1/capabilities\r\nX-Injected: 1",
        "/user@evil.example.invalid/v1",
        " /v1/capabilities",
    ] {
        assert!(
            validate_capabilities_url(sub_url, bad).is_err(),
            "expected capabilities header `{bad}` to be rejected"
        );
    }
}

#[test]
fn manifest_parser_handles_unknown_schema_vs_unknown_provider_and_wire_version() {
    let f = fixture();
    let mut bad_schema = f["manifest_v1"].clone();
    bad_schema["schema_version"] = json!(2);
    let err = parse_manifest_v1(&serde_json::to_vec(&bad_schema).unwrap()).unwrap_err();
    assert_eq!(err, RelayError::UnsupportedSchemaVersion(2));

    // Unknown provider or unknown wire_version excludes only that variant.
    let mut mixed = f["manifest_v1"].clone();
    mixed["profiles"][0]["transports"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "binding_id": "future-provider-01",
            "wire_version": 1,
            "expires_at": 1764283200,
            "provider": "quic_future",
            "parameters": { "opaque": true }
        }));
    mixed["profiles"][0]["transports"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "binding_id": "vk-wire-future",
            "wire_version": 99,
            "expires_at": 1764283200,
            "provider": "vk_turn",
            "parameters": { "opaque": true }
        }));
    let parsed = parse_manifest_v1(&serde_json::to_vec(&mixed).unwrap()).expect("partial accept");
    assert_eq!(parsed.manifest.profiles[0].transports.len(), 2);
    assert_eq!(parsed.skipped_bindings.len(), 2);
    assert_eq!(
        parsed.skipped_bindings[0].reason,
        SkippedBindingReason::UnknownProvider("quic_future".into())
    );
    assert_eq!(
        parsed.skipped_bindings[1].reason,
        SkippedBindingReason::UnsupportedWireVersion(99)
    );
}

#[test]
fn vk_turn_credentials_require_the_vk_specific_wire_and_cover_the_binding_lifetime() {
    let mut manifest = fixture()["manifest_v1"].clone();
    let mut vk = manifest["profiles"][0]["transports"][0].clone();
    let expires_at = vk["expires_at"].as_i64().unwrap();
    vk["wire_version"] = json!(2);
    vk["parameters"]["turn_credentials"] = json!({
        "address": "turn.example.invalid:3478",
        "username": "private-test-user",
        "password": "private-test-password",
        "expires_at": expires_at,
    });
    manifest["profiles"][0]["transports"][0] = vk.clone();

    let parsed = parse_manifest_v1(&serde_json::to_vec(&manifest).unwrap()).unwrap();
    let bindings = &parsed.manifest.profiles[0].transports;
    assert!(parsed.skipped_bindings.is_empty());
    assert_eq!(bindings[0].wire_version, 2);
    assert_eq!(bindings[1].provider, RelayProvider::TelemostSfu);
    let debug = format!("{parsed:?}");
    assert!(!debug.contains("private-test-user"));
    assert!(!debug.contains("private-test-password"));

    for (wire, credential_expiry) in [(1, expires_at), (2, expires_at - 1)] {
        vk["wire_version"] = json!(wire);
        vk["parameters"]["turn_credentials"]["expires_at"] = json!(credential_expiry);
        manifest["profiles"][0]["transports"][0] = vk.clone();
        assert!(parse_manifest_v1(&serde_json::to_vec(&manifest).unwrap()).is_err());
    }
}

#[test]
fn manifest_parser_rejects_duplicate_binding_id_and_invalid_turnable_fields() {
    let f = fixture();

    // Duplicate binding_id across transports.
    let mut dup = f["manifest_v1"].clone();
    dup["profiles"][0]["transports"][1]["binding_id"] = json!("vk-example-vps-xhttp-01");
    let err = parse_manifest_v1(&serde_json::to_vec(&dup).unwrap()).unwrap_err();
    assert_eq!(
        err,
        RelayError::DuplicateBindingId("vk-example-vps-xhttp-01".into())
    );

    // Turnable arbitrary listen address / suggested ports rejected by deny_unknown_fields.
    for unknown_key in ["listen", "ports", "config_path", "subscription_url"] {
        let mut extra = f["manifest_v1"].clone();
        extra["profiles"][0]["transports"][0]["parameters"]["turnable_client"][unknown_key] =
            json!("127.0.0.1:1080");
        assert!(
            parse_manifest_v1(&serde_json::to_vec(&extra).unwrap()).is_err(),
            "expected unknown key `{unknown_key}` to be rejected"
        );
    }

    // Turnable wrong platform_id rejected.
    let mut bad_platform = f["manifest_v1"].clone();
    bad_platform["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["platform_id"] =
        json!("other.example");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&bad_platform).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.platform_id",
            ..
        })
    ));

    // Invalid user_uuid rejected.
    let mut bad_uuid = f["manifest_v1"].clone();
    bad_uuid["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["user_uuid"] =
        json!("not-a-uuid");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&bad_uuid).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.user_uuid",
            ..
        })
    ));

    // Empty call_id rejected.
    let mut bad_call = f["manifest_v1"].clone();
    bad_call["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["call_id"] =
        json!("");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&bad_call).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.call_id",
            ..
        })
    ));

    // Non-TCP socket ("udp") rejected.
    let mut udp_route = f["manifest_v1"].clone();
    udp_route["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["routes"][0]
        ["socket"] = json!("udp");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&udp_route).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.routes[0].socket",
            ..
        })
    ));

    // Multiple routes rejected (must be single TCP route).
    let mut multi_route = f["manifest_v1"].clone();
    let r0 = multi_route["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["routes"]
        [0]
    .clone();
    multi_route["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["routes"]
        .as_array_mut()
        .unwrap()
        .push(r0);
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&multi_route).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.routes",
            ..
        })
    ));

    // UDP-only transport ("none") rejected.
    let mut bad_transport = f["manifest_v1"].clone();
    bad_transport["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["routes"][0]
        ["transport"] = json!("none");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&bad_transport).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.routes[0].transport",
            ..
        })
    ));

    // Unauthenticated/dangerous proto ("none") rejected.
    let mut bad_proto = f["manifest_v1"].clone();
    bad_proto["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["proto"] =
        json!("none");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&bad_proto).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.proto",
            ..
        })
    ));

    // Invalid encryption ("none") rejected.
    let mut bad_enc = f["manifest_v1"].clone();
    bad_enc["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["encryption"] =
        json!("none");
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&bad_enc).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.encryption",
            ..
        })
    ));

    // peers == 0 rejected.
    let mut zero_peers = f["manifest_v1"].clone();
    zero_peers["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["peers"] = json!(0);
    assert!(matches!(
        parse_manifest_v1(&serde_json::to_vec(&zero_peers).unwrap()),
        Err(RelayError::InvalidManifestField {
            field: "turnable_client.peers",
            ..
        })
    ));

    // Invalid ML-KEM-768 pub_key: empty, wrong length, and out-of-modulus (>= 3329).
    let short_key = base64::engine::general_purpose::STANDARD.encode([0u8; 32]);
    let bad_modulus_key = base64::engine::general_purpose::STANDARD
        .encode([0xffu8; ML_KEM_768_ENCAPSULATION_KEY_LEN]);
    for bad_key in [
        "",
        "!!!not-base64!!!",
        short_key.as_str(),
        bad_modulus_key.as_str(),
    ] {
        let mut m = f["manifest_v1"].clone();
        m["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["pub_key"] =
            json!(bad_key);
        assert!(
            matches!(
                parse_manifest_v1(&serde_json::to_vec(&m).unwrap()),
                Err(RelayError::InvalidManifestField {
                    field: "turnable_client.pub_key",
                    ..
                })
            ),
            "expected invalid pub_key `{bad_key}` to be rejected"
        );
    }
}

#[test]
fn turnable_v087_producer_to_adapter_native_json_roundtrip() {
    let f = fixture();
    let expected_native =
        &f["manifest_v1"]["profiles"][0]["transports"][0]["parameters"]["turnable_client"];
    let parsed = parse_manifest_v1(&serde_json::to_vec(&f["manifest_v1"]).unwrap())
        .expect("producer manifest must parse");
    let binding = &parsed.manifest.profiles[0].transports[0];
    let ProviderParameters::VkTurn(vk) = &binding.parameters else {
        panic!("expected vk_turn binding");
    };

    // Serializing `turnable_client` produces the exact native Turnable v0.8.7 JSON
    // schema accepted by `pkg/relay.ClientConfig` (`docs/client/CONFIG.md`).
    let adapter_json: Value = serde_json::to_value(&vk.turnable_client).unwrap();
    assert_eq!(&adapter_json, expected_native);
    assert_eq!(adapter_json["type"], json!("relay"));
    assert_eq!(adapter_json["platform_id"], json!("vk.com"));
    assert_eq!(
        adapter_json["user_uuid"],
        json!("550e8400-e29b-41d4-a716-446655440000")
    );
    assert_eq!(adapter_json["call_id"], json!("123456789"));
    assert_eq!(
        adapter_json["routes"],
        json!([{
            "route_id": "example-vps-reality-10443",
            "socket": "tcp",
            "transport": "mpath"
        }])
    );
    assert_eq!(adapter_json["gateway"], json!("203.0.113.45:26000"));
    assert_eq!(adapter_json["proto"], json!("dtls"));
    assert_eq!(adapter_json["encryption"], json!("handshake"));
    assert_eq!(adapter_json["peers"], json!(5));
    assert_eq!(adapter_json["cloak"], json!("none"));
    assert!(adapter_json.get("ports").is_none());
    assert!(adapter_json.get("mask").is_none());
}

#[test]
fn debug_formatting_and_redacted_summary_never_leak_secrets() {
    let f = fixture();
    let parsed = parse_manifest_v1(&serde_json::to_vec(&f["manifest_v1"]).unwrap()).unwrap();
    let dbg = format!("{:?}", parsed.manifest);
    assert!(!dbg.contains("550e8400-e29b-41d4-a716-446655440000"));
    assert!(!dbg.contains("123456789"));
    assert!(!dbg.contains("AQIDAQIDAQID"));
    assert!(!dbg.contains("telemost.example.invalid"));
    assert!(!dbg.contains("TESTCERT"));
    assert!(!dbg.contains("TESTKEY"));

    let summary = parsed.manifest.profiles[0].transports[0].redacted_summary();
    assert_eq!(summary.binding_id.as_str(), "vk-example-vps-xhttp-01");
    assert_eq!(summary.provider, RelayProvider::VkTurn);
}

#[test]
fn revision_transition_enforces_monotonicity_and_byte_identity_on_equal() {
    let raw_a = br#"{"revision":7,"a":1}"#;
    let raw_b = br#"{"revision":7,"a":2}"#;

    assert!(validate_revision_transition(None, 7, raw_a).is_ok());
    assert!(validate_revision_transition(Some((7, raw_a)), 8, raw_b).is_ok());
    assert!(validate_revision_transition(Some((7, raw_a)), 7, raw_a).is_ok());
    assert_eq!(
        validate_revision_transition(Some((7, raw_a)), 7, raw_b),
        Err(RelayError::RevisionBytesMismatch { revision: 7 })
    );
    assert_eq!(
        validate_revision_transition(Some((7, raw_a)), 6, raw_a),
        Err(RelayError::RevisionRollback {
            previous: 7,
            incoming: 6
        })
    );
}

#[test]
fn raw_eligibility_checks_reject_ineligible_profiles_before_normalization() {
    // WS + TLS is ineligible for relay.
    let ws = "vless://11111111-2222-3333-4444-555555555555@ws.example.invalid:443?type=ws&security=tls&path=/";
    assert_eq!(
        inspect_raw_vless_eligibility(ws),
        RelayEligibility::Ineligible(IneligibleReason::UnsupportedSecurity("tls".into()))
    );

    // XHTTP with downloadSettings in extra is ineligible.
    let split_xhttp = "vless://11111111-2222-3333-4444-555555555555@edge.example.invalid:443?type=xhttp&security=reality&pbk=k&extra=%7B%22downloadSettings%22%3A%7B%22address%22%3A%22dl.example%22%7D%7D";
    assert_eq!(
        inspect_raw_vless_eligibility(split_xhttp),
        RelayEligibility::Ineligible(IneligibleReason::XhttpDownloadSettings)
    );

    // Panel JSON with proxySettings chain or sockopt.interface is ineligible.
    let chained = json!({
        "protocol": "vless",
        "proxySettings": { "tag": "hop-1" },
        "settings": { "address": "edge.example.invalid", "port": 443 },
        "streamSettings": { "network": "xhttp", "security": "reality" }
    });
    assert_eq!(
        inspect_raw_panel_json_eligibility(&chained),
        RelayEligibility::Ineligible(IneligibleReason::ProxyChain)
    );

    let bound = json!({
        "protocol": "vless",
        "settings": { "address": "edge.example.invalid", "port": 443 },
        "streamSettings": {
            "network": "xhttp",
            "security": "reality",
            "sockopt": { "interface": "en0" }
        }
    });
    assert_eq!(
        inspect_raw_panel_json_eligibility(&bound),
        RelayEligibility::Ineligible(IneligibleReason::ExplicitInterfaceBinding)
    );
}

#[test]
fn raw_vless_eligibility_rejects_duplicate_params_and_double_encoded_or_malformed_extra() {
    // Duplicate routing/transport/security query parameters must be rejected (no parser differential).
    let dup_type = "vless://11111111-2222-3333-4444-555555555555@edge.example.invalid:443?type=ws&type=xhttp&security=reality&pbk=k";
    assert_eq!(
        inspect_raw_vless_eligibility(dup_type),
        RelayEligibility::Ineligible(IneligibleReason::DuplicateRawParameter("type".into()))
    );

    let dup_sec = "vless://11111111-2222-3333-4444-555555555555@edge.example.invalid:443?type=xhttp&security=tls&security=reality&pbk=k";
    assert_eq!(
        inspect_raw_vless_eligibility(dup_sec),
        RelayEligibility::Ineligible(IneligibleReason::DuplicateRawParameter("security".into()))
    );

    let dup_mode = "vless://11111111-2222-3333-4444-555555555555@edge.example.invalid:443?type=xhttp&security=reality&pbk=k&mode=packet-up&mode=stream-up";
    assert_eq!(
        inspect_raw_vless_eligibility(dup_mode),
        RelayEligibility::Ineligible(IneligibleReason::DuplicateRawParameter("mode".into()))
    );

    // Double-percent-encoded xhttp extra containing downloadSettings (matching vless.rs::parse_extra).
    let double_encoded = "vless://11111111-2222-3333-4444-555555555555@edge.example.invalid:443?type=xhttp&security=reality&pbk=k&extra=%257B%2522downloadSettings%2522%253A%257B%2522address%2522%253A%2522dl.example%2522%257D%257D";
    assert_eq!(
        inspect_raw_vless_eligibility(double_encoded),
        RelayEligibility::Ineligible(IneligibleReason::XhttpDownloadSettings)
    );

    // Malformed xhttp extra JSON is rejected instead of silently ignored.
    let bad_extra = "vless://11111111-2222-3333-4444-555555555555@edge.example.invalid:443?type=xhttp&security=reality&pbk=k&extra=not-json";
    assert!(matches!(
        inspect_raw_vless_eligibility(bad_extra),
        RelayEligibility::Ineligible(IneligibleReason::MalformedProfile(_))
    ));
}

#[test]
fn turnable_v087_accepts_optional_display_name_from_compiled_cli() {
    let f = fixture();
    let mut with_name = f["manifest_v1"].clone();
    with_name["profiles"][0]["transports"][0]["parameters"]["turnable_client"]["name"] =
        json!("subscription-node-reality");
    let parsed = parse_manifest_v1(&serde_json::to_vec(&with_name).unwrap())
        .expect("optional display-only name should be accepted");
    let ProviderParameters::VkTurn(vk) = &parsed.manifest.profiles[0].transports[0].parameters
    else {
        panic!("expected vk_turn");
    };
    assert_eq!(
        vk.turnable_client.name.as_deref(),
        Some("subscription-node-reality")
    );
}
