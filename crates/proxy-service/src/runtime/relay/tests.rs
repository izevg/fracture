use std::time::Duration;

use proxy_core::relay::{parse_manifest_v1, RelayProvider};
use tokio::io::{duplex, sink, AsyncWriteExt, BufReader};
use tokio::time::{timeout, Instant};

use super::{ActiveRelay, FailureKind, Pipe, SessionKey, SidecarError, MAX_FRAME_BYTES};

#[test]
fn binds_only_a_routed_profile_with_the_exact_original_outbound() {
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap();
    let body = fixture["raw_subscription_body"].as_str().unwrap();
    let now = fixture["now_unix"].as_i64().unwrap();
    let manifest = parse_manifest_v1(&serde_json::to_vec(&fixture["manifest_v1"]).unwrap())
        .unwrap()
        .manifest;
    let verified = crate::subscription::discovery::CommittedBody {
        digest: proxy_core::relay::subscription_digest(body.as_bytes()),
        profiles: proxy_core::protocol::subscription_body::relay_profile_fingerprints(body),
    };
    let mut outbound = proxy_core::relay::canonical_outbound_from_link(body.trim()).unwrap();
    outbound["tag"] = "proxy-reality-1".into();
    let mut changed = outbound.clone();
    changed["tag"] = "proxy-reality-2".into();
    changed["streamSettings"]["xhttpSettings"]["host"] = "different.example".into();
    let config = serde_json::json!({
        "outbounds": [outbound, changed],
        "routing": { "balancers": [{ "tag": "proxy-auto" }] }
    });

    let automatic =
        super::planning::bindings(&config, Some("proxy-auto"), &manifest, &verified, now);
    let mismatched =
        super::planning::bindings(&config, Some("proxy-reality-2"), &manifest, &verified, now);

    assert_eq!(automatic.len(), 2);
    assert!(automatic
        .iter()
        .all(|planned| planned.tag == "proxy-reality-1"));
    assert!(mismatched.is_empty());
}

#[test]
fn relay_session_keeps_the_mixed_listener_without_background_probes() {
    use proxy_core::relay::PreparedRelay;
    use proxy_core::{AppConfig, SubscriptionSource};

    use crate::runtime::engine::XrayEngine;
    use crate::state::InnerState;
    use crate::subscription::{cache::SubscriptionCache, discovery::CommittedBody};

    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap();
    let body = fixture["raw_subscription_body"].as_str().unwrap();
    let now = fixture["now_unix"].as_i64().unwrap();
    let manifest = parse_manifest_v1(&serde_json::to_vec(&fixture["manifest_v1"]).unwrap())
        .unwrap()
        .manifest;
    let verified = CommittedBody {
        digest: proxy_core::relay::subscription_digest(body.as_bytes()),
        profiles: proxy_core::protocol::subscription_body::relay_profile_fingerprints(body),
    };
    let mut outbound = proxy_core::relay::canonical_outbound_from_link(body.trim()).unwrap();
    outbound["tag"] = "proxy-xhttp-1".into();
    let routing = serde_json::json!({ "outbounds": [outbound] });
    let candidate = super::planning::bindings(&routing, None, &manifest, &verified, now)
        .into_iter()
        .find(|candidate| candidate.binding.provider == RelayProvider::TelemostSfu)
        .expect("eligible Telemost binding");
    let temp = tempfile::tempdir().unwrap();
    let app_config = temp.path().join("config.toml");
    let xray_config = temp.path().join("xray.json");
    let mut state = InnerState::with_paths(
        AppConfig::default(),
        app_config,
        XrayEngine::new(temp.path().join("xray"), xray_config),
        temp.path().to_path_buf(),
    );
    state.subscription_cache = Some(SubscriptionCache::new(
        &SubscriptionSource::Inline { body: body.into() },
        vec![body.trim().into()],
        None,
    ));

    let bytes = candidate
        .build_config(
            &state,
            &PreparedRelay {
                generation: 1,
                lease_id: "fixture".into(),
                loopback_port: 24567,
                physical_endpoints: Vec::new(),
            },
        )
        .expect("usable relay session configuration");
    let config: serde_json::Value = serde_json::from_slice(&bytes).unwrap();

    assert_eq!(config["inbounds"][0]["protocol"], "mixed");
    assert_eq!(config["inbounds"][0]["port"], state.config.local_port);
    assert_eq!(
        config["outbounds"][0]["settings"]["vnext"][0]["port"],
        24567
    );
    assert!(config.get("burstObservatory").is_none());
}

fn session_key() -> SessionKey {
    SessionKey {
        generation: 7,
        network_epoch: 3,
    }
}

#[tokio::test]
async fn prepares_only_after_the_accepted_lease_reports_ready() {
    let frames = concat!(
        "{\"version\":1,\"kind\":\"accepted\",\"generation\":7,\"network_epoch\":3,\"lease\":9}\n",
        "{\"version\":1,\"kind\":\"preparing\",\"generation\":7,\"network_epoch\":3,\"lease\":9,\"phase\":\"preparing\"}\n",
        "{\"version\":1,\"kind\":\"ready\",\"generation\":7,\"network_epoch\":3,\"lease\":9,\"phase\":\"ready\",\"loopback_port\":24567}\n",
    );
    let mut pipe = Pipe::new(BufReader::new(frames.as_bytes()), sink());

    let prepared = pipe.read_ready(session_key()).await.unwrap();

    assert_eq!((prepared.lease, prepared.port.get()), (9, 24567));
}

#[tokio::test]
async fn rejects_ready_with_wrong_lease_generation_epoch_or_version() {
    let accepted =
        "{\"version\":1,\"kind\":\"accepted\",\"generation\":7,\"network_epoch\":3,\"lease\":9}\n";
    let bad_coordinates = [(1, 7, 3, 10), (1, 8, 3, 9), (1, 7, 4, 9), (2, 7, 3, 9)];

    for (version, generation, epoch, lease) in bad_coordinates {
        let frames = format!(
            "{accepted}{{\"version\":{version},\"kind\":\"ready\",\"generation\":{generation},\"network_epoch\":{epoch},\"lease\":{lease},\"phase\":\"ready\",\"loopback_port\":24567}}\n"
        );
        let mut pipe = Pipe::new(BufReader::new(frames.as_bytes()), sink());

        let result = pipe.read_ready(session_key()).await;

        assert!(matches!(result, Err(SidecarError::Protocol)));
    }
}

#[tokio::test]
async fn rejects_ready_before_acceptance_and_ready_with_zero_port() {
    let ready = "{\"version\":1,\"kind\":\"ready\",\"generation\":7,\"network_epoch\":3,\"lease\":9,\"phase\":\"ready\",\"loopback_port\":";
    let frames = [
        format!("{ready}24567}}\n"),
        format!(
            "{{\"version\":1,\"kind\":\"accepted\",\"generation\":7,\"network_epoch\":3,\"lease\":9}}\n{ready}0}}\n",
        ),
    ];

    for frames in frames {
        let mut pipe = Pipe::new(BufReader::new(frames.as_bytes()), sink());

        let result = pipe.read_ready(session_key()).await;

        assert!(matches!(result, Err(SidecarError::Protocol)));
    }
}

#[tokio::test]
async fn returns_typed_provider_failure_without_provider_text() {
    let frames = concat!(
        "{\"version\":1,\"kind\":\"accepted\",\"generation\":7,\"network_epoch\":3,\"lease\":9}\n",
        "{\"version\":1,\"kind\":\"failed\",\"generation\":7,\"network_epoch\":3,\"lease\":9,\"phase\":\"failed\",\"error_kind\":\"bootstrap_unavailable\",\"reason\":\"private provider details\"}\n",
    );
    let mut pipe = Pipe::new(BufReader::new(frames.as_bytes()), sink());

    let error = pipe.read_ready(session_key()).await.unwrap_err();

    assert!(matches!(
        error,
        SidecarError::Provider(FailureKind::BootstrapUnavailable)
    ));
    assert!(!error.to_string().contains("private provider details"));
}

#[tokio::test]
async fn accepts_valid_json_at_the_read_frame_limit() {
    let mut frame = br#"{"kind":"hello"}"#.to_vec();
    frame.resize(MAX_FRAME_BYTES, b' ');
    frame.push(b'\n');
    let mut pipe = Pipe::new(BufReader::new(frame.as_slice()), sink());

    let message = pipe.read::<serde_json::Value>().await.unwrap();

    assert_eq!(message, serde_json::json!({"kind": "hello"}));
}

#[tokio::test]
async fn rejects_valid_json_one_byte_above_the_read_frame_limit() {
    let mut frame = br#"{"kind":"hello"}"#.to_vec();
    frame.resize(MAX_FRAME_BYTES + 1, b' ');
    frame.push(b'\n');
    let mut pipe = Pipe::new(BufReader::new(frame.as_slice()), sink());

    let result = pipe.read::<serde_json::Value>().await;

    assert!(matches!(result, Err(SidecarError::Protocol)));
}

#[tokio::test]
async fn rejects_valid_json_without_a_frame_delimiter() {
    let frame = br#"{"kind":"hello"}"#;
    let mut pipe = Pipe::new(BufReader::new(frame.as_slice()), sink());

    let result = pipe.read::<serde_json::Value>().await;

    assert!(matches!(result, Err(SidecarError::Protocol)));
}

#[tokio::test]
async fn preserves_a_partial_frame_when_the_reader_is_cancelled() {
    let (read_end, mut write_end) = duplex(256);
    let mut pipe = Pipe::new(BufReader::new(read_end), sink());
    write_end.write_all(b"{\"version\":1,").await.unwrap();

    let read_was_pending = tokio::select! {
        biased;
        _ = pipe.read::<serde_json::Value>() => false,
        () = std::future::ready(()) => true,
    };
    write_end.write_all(b"\"kind\":\"hello\"}\n").await.unwrap();
    let resumed = pipe.read::<serde_json::Value>().await.unwrap();

    assert!(read_was_pending);
    assert_eq!(resumed, serde_json::json!({"version": 1, "kind": "hello"}));
}

#[tokio::test]
#[ignore = "requires the built fracture-relay path in FRACTURE_TEST_RELAY"]
async fn real_sidecar_decodes_prepare_and_preserves_vk_bootstrap_failure() {
    let executable = std::env::var_os("FRACTURE_TEST_RELAY").expect("set FRACTURE_TEST_RELAY");
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap();
    let manifest = serde_json::to_vec(&fixture["manifest_v1"]).unwrap();
    let mut binding = parse_manifest_v1(&manifest)
        .unwrap()
        .manifest
        .profiles
        .into_iter()
        .flat_map(|profile| profile.transports)
        .find(|binding| binding.provider == RelayProvider::VkTurn)
        .unwrap();
    binding.expires_at = chrono::Utc::now().timestamp() + 60;

    let result = ActiveRelay::prepare(
        std::path::Path::new(&executable),
        &binding,
        session_key(),
        Instant::now() + Duration::from_secs(5),
    )
    .await;

    assert!(matches!(
        result,
        Err(SidecarError::Provider(FailureKind::BootstrapUnavailable))
    ));
}

#[tokio::test]
#[ignore = "requires the pinned Xray binary path in FRACTURE_TEST_XRAY"]
async fn real_xray_reads_ephemeral_stdin_config_and_preserves_saved_config() {
    let executable = std::env::var_os("FRACTURE_TEST_XRAY").expect("set FRACTURE_TEST_XRAY");
    let dir = tempfile::tempdir().unwrap();
    let saved_path = dir.path().join("saved.json");
    tokio::fs::write(&saved_path, b"original").await.unwrap();
    let listener = tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = serde_json::json!({
        "inbounds": [{
            "listen": "127.0.0.1",
            "port": port,
            "protocol": "socks",
            "settings": { "auth": "noauth" }
        }],
        "outbounds": [{ "protocol": "freedom" }]
    });
    let mut engine = tokio::task::spawn_blocking({
        let saved_path = saved_path.clone();
        move || crate::runtime::engine::XrayEngine::new(executable.into(), saved_path)
    })
    .await
    .unwrap();
    drop(listener);

    engine
        .start_inline(&serde_json::to_vec(&config).unwrap())
        .await
        .unwrap();
    let ready = timeout(
        Duration::from_secs(5),
        super::probe::wait_for_listener(&engine, port),
    )
    .await
    .unwrap();
    engine.stop().await.unwrap();

    assert!(ready);
    assert_eq!(tokio::fs::read(saved_path).await.unwrap(), b"original");
    assert!(
        tokio::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
            .await
            .is_ok()
    );
}
