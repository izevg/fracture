use super::*;

fn config_file() -> Value {
    json!({
        "listen": "127.0.0.1:18191",
        "upstream": "127.0.0.1:18190",
        "origin_host": "subscription.example.invalid",
        "ticket_ttl_secs": 30,
        "subscriptions": [],
    })
}

#[test]
fn config_at_the_byte_limit_is_accepted() {
    let mut body = serde_json::to_vec(&config_file()).unwrap();
    body.resize(MAX_CONFIG_BYTES, b' ');

    let result = Config::parse(&body);

    assert!(result.is_ok());
}

#[test]
fn config_over_the_byte_limit_is_rejected() {
    let mut body = serde_json::to_vec(&config_file()).unwrap();
    body.resize(MAX_CONFIG_BYTES + 1, b' ');

    let result = Config::parse(&body);

    assert!(matches!(result, Err(crate::Error::Config)));
}

#[test]
fn config_rejects_invalid_local_origin_and_ticket_lifetime() {
    for (field, unsafe_value) in [
        ("listen", json!("127.0.0.1:18190")),
        ("listen", json!("192.0.2.1:18191")),
        ("listen", json!("[::1]:18191")),
        ("listen", json!("127.0.0.1:0")),
        ("upstream", json!("192.0.2.1:18190")),
        ("origin_host", json!("user@subscription.example.invalid")),
        ("origin_host", json!("https://subscription.example.invalid")),
        ("ticket_ttl_secs", json!(0)),
        ("ticket_ttl_secs", json!(61)),
    ] {
        let mut config = config_file();
        config[field] = unsafe_value;
        let body = serde_json::to_vec(&config).unwrap();

        let result = Config::parse(&body);

        assert!(matches!(result, Err(crate::Error::Config)), "{field}");
    }
}

#[test]
fn inventory_accepts_subscription_targets_with_a_query() {
    let target = "/sub/example?format=json";

    let is_valid = valid_target(target);

    assert!(is_valid);
}

#[test]
fn inventory_enforces_the_target_length_limit() {
    let at_limit = format!("/sub/example?x={}", "a".repeat(2033));
    let over_limit = format!("{at_limit}x");

    let accepted_at_limit = valid_target(&at_limit);
    let accepted_over_limit = valid_target(&over_limit);

    assert_eq!(at_limit.len(), 2048);
    assert!(accepted_at_limit);
    assert!(!accepted_over_limit);
}

#[test]
fn inventory_rejects_invalid_subscription_targets() {
    for invalid in [
        "_relative",
        "/",
        "//subscription.example.invalid",
        "/_fracture/v1/capabilities",
        "/sub/%2e%2e",
        "/sub/example?request=bad\\path",
        "/sub/example#fragment",
    ] {
        let is_valid = valid_target(invalid);

        assert!(!is_valid, "{invalid}");
    }
}

fn enrollment() -> Enrollment {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap();
    let manifest = &fixture["manifest_v1"];
    let mut profile = manifest["profiles"][0].clone();
    let mut binding = profile["transports"][0].clone();
    binding["expires_at"] = manifest["expires_at"].clone();
    profile["transports"] = json!([binding]);
    serde_json::from_value(json!({
        "subscriber_id": "fixture",
        "target": "/sub/example",
        "revision": manifest["revision"],
        "expires_at": manifest["expires_at"],
        "subscription_digest": manifest["subscription_digest"],
        "profiles": [profile],
    }))
    .unwrap()
}

#[test]
fn publisher_rejects_an_unsupported_wire_version() {
    let mut entry = enrollment();
    entry.profiles[0]["transports"][0]["wire_version"] = json!(99);

    let result = entry.validate();

    assert!(matches!(result, Err(crate::Error::Config)));
}

#[test]
fn publisher_rejects_a_binding_that_outlives_its_manifest() {
    let mut entry = enrollment();
    entry.profiles[0]["transports"][0]["expires_at"] = json!(entry.expires_at + 1);

    let result = entry.validate();

    assert!(matches!(result, Err(crate::Error::Config)));
}

#[test]
fn publisher_enforces_manifest_lifetime_boundaries() {
    let entry = enrollment();
    let expires_at = entry.expires_at;
    let subscription = entry.validate().unwrap();

    for (now, expected) in [
        (expires_at, false),
        (expires_at - MAX_MANIFEST_TTL_SECS, true),
        (expires_at - MAX_MANIFEST_TTL_SECS - 1, false),
    ] {
        let is_current = subscription.is_current(now);

        assert_eq!(is_current, expected, "now={now}");
    }
}

#[test]
fn publisher_retains_authorized_vk_turn_parameters_within_their_expiry() {
    let mut enrollment = enrollment();
    let expiry = enrollment.expires_at;
    let binding = &mut enrollment.profiles[0]["transports"][0];
    binding["wire_version"] = json!(2);
    binding["parameters"]["turn_credentials"] = json!({
        "address": "turn.example.invalid:3478",
        "username": "fixture-user",
        "password": "fixture-password",
        "expires_at": expiry,
    });

    let subscription = enrollment.validate().expect("valid VK TURN enrollment");
    let encoded = serde_json::to_value(&subscription.snapshot).unwrap();
    let is_current_at_expiry = subscription.is_current(expiry);

    assert_eq!(encoded["profiles"][0]["transports"][0]["wire_version"], 2);
    assert_eq!(
        encoded["profiles"][0]["transports"][0]["parameters"]["turn_credentials"]["expires_at"],
        expiry
    );
    assert!(!is_current_at_expiry);
}
