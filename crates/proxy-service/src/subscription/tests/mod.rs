use super::apply::{regenerate_xray_config, xray_config_lacks_telemetry};
use super::*;
use proxy_core::{AppConfig, IpcErrorKind};
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::ProxySnapshot;
use std::fs;
use std::path::PathBuf;

enum TestAdapter {
    Healthy,
    DisableFails,
}

impl SystemProxyAdapter for TestAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        match self {
            Self::Healthy => Ok(()),
            Self::DisableFails => Err(OsProxyError::OperationFailed(
                "simulated disable failure".into(),
            )),
        }
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        Ok(ProxyStatusReport::disabled(&[]))
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        Ok(ProxySnapshot::empty())
    }

    fn restore(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        self.disable()
    }
}

const SAMPLE_VLESS: &str =
    "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

#[test]
fn xray_config_lacks_telemetry_detects_missing_metrics_block() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("xray-config.json");
    fs::write(&path, r#"{"log":{"loglevel":"info"},"inbounds":[]}"#).expect("write");
    assert!(xray_config_lacks_telemetry(&path));
}

#[test]
fn xray_config_lacks_telemetry_accepts_telemetry_ready_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("xray-config.json");
    fs::write(
        &path,
        r#"{
              "stats": {},
              "metrics": {"tag":"fracture-metrics","listen":"127.0.0.1:12435"},
              "policy": {"system": {"statsInboundUplink": true, "statsInboundDownlink": true}}
            }"#,
    )
    .expect("write");
    assert!(!xray_config_lacks_telemetry(&path));
}

fn mock_xray_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
}

fn test_state(dir: &tempfile::TempDir) -> InnerState {
    let config_path = dir.path().join("config.toml");
    let xray_config_path = dir.path().join("xray-config.json");
    let config = AppConfig {
        xray_config_path: Some(xray_config_path.to_string_lossy().into_owned()),
        ..Default::default()
    };

    let engine = crate::runtime::engine::XrayEngine::new(mock_xray_bin(), xray_config_path);
    let state = InnerState::with_paths(config, config_path, engine, dir.path().join("state"));
    state.set_adapter(std::sync::Arc::new(TestAdapter::Healthy));
    state
}

#[test]
fn rejects_empty_url_source() {
    assert!(!source_is_valid(&SubscriptionSource::Url {
        url: "  ".to_string()
    }));
}

#[test]
fn accepts_nonempty_local_file_source() {
    assert!(source_is_valid(&SubscriptionSource::LocalFile {
        path: "/tmp/sub.txt".to_string()
    }));
}

#[test]
fn accepts_nonempty_inline_source() {
    assert!(source_is_valid(&SubscriptionSource::Inline {
        body: SAMPLE_VLESS.to_string()
    }));
}

fn inline_sample() -> SubscriptionSource {
    SubscriptionSource::Inline {
        body: SAMPLE_VLESS.to_string(),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn follows_panel_auto_policy_after_reloading_the_subscription_cache() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(&dir);
    let auto: serde_json::Value = serde_json::from_str(include_str!(
        "../../../tests/support/fixtures/subscriptions/3x-ui-auto.json"
    ))
    .unwrap();
    let individual = |index: usize| {
        serde_json::json!({
            "remarks": format!("Entry {}", index + 1),
            "outbounds": [auto["outbounds"][index].clone()],
            "routing": {"rules": [{"network": "tcp,udp", "outboundTag": "proxy"}]},
        })
    };
    let source = SubscriptionSource::Inline {
        body: serde_json::json!([individual(1), auto, individual(0)]).to_string(),
    };

    let response = install_subscription(&mut state, source, &Progress::none()).await;
    assert!(matches!(
        response.last(),
        Some(IpcResponse::Subscription { .. })
    ));
    assert_eq!(
        state.config.selected_profile_tag.as_deref(),
        Some("proxy-auto")
    );

    state.subscription_cache = None;
    let config = regenerate_xray_config(&mut state).await.unwrap().config;
    let balancer = &config["routing"]["balancers"][0];
    assert_eq!(balancer["strategy"]["type"], "leastPing");
    assert_eq!(balancer["fallbackTag"], "proxy-xhttp-1");
    assert_eq!(config["burstObservatory"]["pingConfig"]["interval"], "1m");
    assert_ne!(
        config["burstObservatory"]["pingConfig"]["connectivity"],
        "http://127.0.0.1:12345"
    );
    assert_eq!(config["inbounds"][0]["listen"], "127.0.0.1");
    assert!(config["outbounds"]
        .as_array()
        .unwrap()
        .iter()
        .all(|o| { o.pointer("/settings/redirect").is_none() }));
    assert_eq!(
        config["outbounds"][1]["streamSettings"]["realitySettings"]["fingerprint"],
        "firefox"
    );
    let out = &config["outbounds"];
    assert_eq!(
        out[1]["streamSettings"]["xhttpSettings"]["host"],
        "a-sni.example.com"
    );
    assert_eq!(
        out[1]["streamSettings"]["xhttpSettings"]["extra"],
        serde_json::json!({"xPaddingBytes": "100-1000"})
    );
    assert!(out[0]
        .pointer("/streamSettings/xhttpSettings/extra/xPaddingBytes")
        .is_none());

    let selected = select_profile(&mut state, "proxy-xhttp-2".into()).await;
    assert!(matches!(
        selected.last(),
        Some(IpcResponse::Subscription { .. })
    ));
    let config = regenerate_xray_config(&mut state).await.unwrap().config;
    let routing = &config["routing"];
    assert!(routing.get("balancers").is_none());
    assert_eq!(
        routing["rules"].as_array().unwrap().last().unwrap()["outboundTag"],
        "proxy-xhttp-2"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn keeps_selected_endpoint_when_subscription_order_changes() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = test_state(&dir);
    let a = SAMPLE_VLESS;
    let b =
        "vless://uuid@second.example.com:443?type=tcp&security=reality&pbk=abc&fp=chrome#second";
    for body in [format!("{a}\n{b}"), format!("{b}\n{a}")] {
        let response = install_subscription(
            &mut state,
            SubscriptionSource::Inline { body },
            &Progress::none(),
        )
        .await;
        assert!(matches!(
            response.last(),
            Some(IpcResponse::Subscription { .. })
        ));
    }
    assert_eq!(
        state.config.selected_profile_tag.as_deref(),
        Some("proxy-reality-2")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn regenerate_xray_config_writes_config_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let error_log = dir.path().join("isolated.log");
    let mut state = test_state(&dir);
    state.xray_error_log_path = error_log.clone();
    state.config.subscription_source = Some(inline_sample());

    let result = regenerate_xray_config(&mut state)
        .await
        .expect("regenerate");

    assert_eq!(result.profile_count, 1);
    let persisted: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&state.xray_config_path).expect("read config"))
            .expect("parse config");
    assert_eq!(
        persisted["log"]["error"],
        error_log.to_string_lossy().as_ref()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn regenerate_preserves_existing_config_on_validation_failure() {
    let dir = tempfile::tempdir().expect("tempdir");

    let mut state = test_state(&dir);
    state.config.subscription_source = Some(inline_sample());

    regenerate_xray_config(&mut state)
        .await
        .expect("initial regenerate");

    let existing = fs::read_to_string(&state.xray_config_path).expect("read existing");

    let failing_bin = dir.path().join("failing-xray.sh");
    fs::write(
        &failing_bin,
        "#!/bin/sh\nif [ \"$2\" = \"-test\" ]; then exit 1; fi\nexit 0\n",
    )
    .expect("write mock");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&failing_bin, fs::Permissions::from_mode(0o755)).expect("chmod");
    }

    state.xray_engine =
        crate::runtime::engine::XrayEngine::new(failing_bin, state.xray_config_path.clone());

    let error = regenerate_xray_config(&mut state)
        .await
        .expect_err("validation should fail");
    assert_eq!(error.code, "xray.validation_failed");

    let kept = fs::read_to_string(&state.xray_config_path).expect("read kept");
    assert_eq!(kept, existing);
}

#[cfg(unix)]
#[tokio::test]
async fn delete_subscription_stops_engine_and_clears_config() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sub_path = dir.path().join("sub.txt");
    fs::write(&sub_path, SAMPLE_VLESS).expect("write subscription");

    let mut state = test_state(&dir);
    state.config.subscription_source = Some(SubscriptionSource::LocalFile {
        path: sub_path.to_string_lossy().into_owned(),
    });
    state.config.subscription_metadata = SubscriptionMetadata {
        last_update: Some(Utc::now()),
        profile_count: 1,
        last_error: Some("stale error".to_string()),
        capabilities: Default::default(),
        profile_selection_notice: None,
    };
    state.config.transport_tuning.profile =
        proxy_core::xray::tuning::TransportTuningProfile::Conservative;
    state.config.selected_profile_tag = Some("proxy-reality-1".to_string());
    state.last_error = Some(ProxyError::new(
        IpcErrorKind::Internal,
        "test.stale",
        "stale service error",
    ));
    fs::write(&state.xray_config_path, r#"{"log":{}}"#).expect("write xray config");
    state.xray_engine.start().await.expect("start engine");

    let responses = delete_subscription(&mut state).await;
    assert_eq!(responses.len(), 1);
    assert!(matches!(responses[0], IpcResponse::Ok));

    assert!(state.config.subscription_source.is_none());
    assert_eq!(
        state.config.subscription_metadata,
        SubscriptionMetadata::default()
    );
    assert_eq!(
        state.config.transport_tuning.profile,
        proxy_core::xray::tuning::TransportTuningProfile::Off
    );
    assert!(state.config.selected_profile_tag.is_none());
    assert!(!state.xray_engine.is_running());
    assert!(!state.xray_config_path.exists());
    assert!(state.last_error.is_none());

    let persisted = store::load(&state.config_path).expect("load persisted config");
    assert!(persisted.subscription_source.is_none());
    assert_eq!(
        persisted.subscription_metadata,
        SubscriptionMetadata::default()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn delete_subscription_returns_error_when_proxy_disable_fails() {
    let dir = tempfile::tempdir().expect("tempdir");
    let sub_path = dir.path().join("sub.txt");
    fs::write(&sub_path, SAMPLE_VLESS).expect("write subscription");

    let mut state = test_state(&dir);
    state.config.subscription_source = Some(SubscriptionSource::LocalFile {
        path: sub_path.to_string_lossy().into_owned(),
    });
    state.config.subscription_metadata = SubscriptionMetadata {
        last_update: Some(Utc::now()),
        profile_count: 1,
        last_error: None,
        capabilities: Default::default(),
        profile_selection_notice: None,
    };
    fs::write(&state.xray_config_path, r#"{"log":{}}"#).expect("write xray config");
    state.xray_engine.start().await.expect("start engine");
    state.set_adapter(std::sync::Arc::new(TestAdapter::DisableFails));
    state.adapter_holder().set_owned_endpoint(Some((
        proxy_core::consts::net::LOOPBACK_HOST.into(),
        proxy_core::consts::net::DEFAULT_MIXED_PORT,
    )));

    let responses = delete_subscription(&mut state).await;
    assert_eq!(responses.len(), 1);
    match &responses[0] {
        IpcResponse::Error { error, .. } => {
            assert_eq!(error.code, "proxy.os_failed");
        }
        other => panic!("expected Error, got {other:?}"),
    }

    assert!(state.config.subscription_source.is_some());
    assert_eq!(state.config.subscription_metadata.profile_count, 1);
    assert!(state.xray_engine.is_running());
    assert!(state.xray_config_path.exists());
    assert!(matches!(
        state.last_error.as_ref(),
        Some(err) if err.code == "proxy.os_failed"
    ));
}

#[tokio::test]
async fn select_profile_requires_installed_subscription() {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut state = test_state(&dir);

    let responses = select_profile(&mut state, "proxy-ws-1".to_string()).await;
    assert_eq!(responses.len(), 1);
    match &responses[0] {
        IpcResponse::Error { error, .. } => {
            assert_eq!(error.code, "subscription.not_installed");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[tokio::test]
async fn select_profile_rejects_unknown_tag() {
    let dir = tempfile::tempdir().expect("tempdir");

    let mut state = test_state(&dir);
    state.config.subscription_source = Some(inline_sample());

    let responses = select_profile(&mut state, "proxy-nonexistent-1".to_string()).await;
    assert_eq!(responses.len(), 1);
    match &responses[0] {
        IpcResponse::Error { error, .. } => {
            assert_eq!(error.code, "profile.not_found");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn select_profile_persists_tag_and_clears_notice() {
    let dir = tempfile::tempdir().expect("tempdir");

    let mut state = test_state(&dir);
    state.config.subscription_source = Some(inline_sample());
    state.config.subscription_metadata.profile_selection_notice = Some("stale notice".to_string());

    let responses = select_profile(&mut state, "proxy-reality-1".to_string()).await;
    assert_eq!(responses.len(), 1);
    match &responses[0] {
        IpcResponse::Subscription { metadata } => {
            assert!(
                metadata.profile_selection_notice.is_none(),
                "notice should be cleared"
            );
        }
        other => panic!("expected Subscription, got {other:?}"),
    }

    assert_eq!(
        state.config.selected_profile_tag.as_deref(),
        Some("proxy-reality-1")
    );
    assert!(state
        .config
        .subscription_metadata
        .profile_selection_notice
        .is_none());
}

#[cfg(unix)]
#[tokio::test]
async fn update_subscription_sets_notice_when_selected_profile_tag_is_stale() {
    let dir = tempfile::tempdir().expect("tempdir");
    let reality = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=reality.example.com&fp=chrome#Reality";
    let ws = "vless://22222222-2222-2222-2222-222222222222@ws.example.com:443?type=ws&security=tls&path=/ws&host=ws.example.com&sni=ws.example.com&fp=chrome#WS";
    let body = format!("{reality}\n{ws}");

    let mut state = test_state(&dir);
    state.config.subscription_source = Some(SubscriptionSource::Inline { body: body.clone() });

    let install_responses = run_subscription_flow(
        &mut state,
        SubscriptionSource::Inline { body },
        &Progress::none(),
    )
    .await;
    assert!(matches!(
        install_responses.last(),
        Some(IpcResponse::Subscription { .. })
    ));

    state.config.selected_profile_tag = Some("proxy-reality-1".to_string());
    state.config.subscription_source = Some(SubscriptionSource::Inline {
        body: ws.to_string(),
    });

    let update_responses = update_subscription(&mut state, &Progress::none()).await;
    assert!(matches!(
        update_responses.last(),
        Some(IpcResponse::Subscription { .. })
    ));

    assert!(
        state
            .config
            .subscription_metadata
            .profile_selection_notice
            .as_ref()
            .is_some_and(|notice| !notice.is_empty()),
        "expected fallback notice when selected tag disappears after update"
    );
    assert_ne!(
        state.config.selected_profile_tag.as_deref(),
        Some("proxy-reality-1")
    );
}
