//! IPC contract tests: every command and response variant round-trips through JSON.

use proxy_core::profile::features::{
    aggregate_subscription_capabilities, build_profile_descriptor_from_vless_params,
    SubscriptionCapabilities,
};
use proxy_core::{
    AppConfig, BypassEntry, ConnectionMode, IpcCommand, IpcErrorKind, IpcResponse, LogEvent,
    LogLevel, LogSource, MetricsSource, ProxyError, RuleKind, RuntimeMetricsSnapshot,
    SubscriptionProgress, SubscriptionProgressPhase, SubscriptionSource, WhitelistEntry,
};

fn roundtrip_command(command: IpcCommand) {
    let json = serde_json::to_string(&command).expect("serialize command");
    let decoded: IpcCommand = serde_json::from_str(&json).expect("deserialize command");
    assert_eq!(decoded, command);
}

fn roundtrip_response(response: IpcResponse) {
    let json = serde_json::to_string(&response).expect("serialize response");
    let decoded: IpcResponse = serde_json::from_str(&json).expect("deserialize response");
    assert_eq!(decoded, response);
}

#[test]
fn all_ipc_commands_roundtrip() {
    roundtrip_command(IpcCommand::GetStatus);
    roundtrip_command(IpcCommand::GetMetrics);
    roundtrip_command(IpcCommand::EnableProxy);
    roundtrip_command(IpcCommand::DisableProxy);
    roundtrip_command(IpcCommand::Connect {
        mode: None,
        allow_relay_fallback: None,
        preferred_binding_id: None,
    });
    roundtrip_command(IpcCommand::Connect {
        mode: Some(ConnectionMode::Proxy),
        allow_relay_fallback: Some(true),
        preferred_binding_id: Some("vk-turn-fvds1".to_string()),
    });
    roundtrip_command(IpcCommand::Connect {
        mode: Some(ConnectionMode::Tunnel),
        allow_relay_fallback: None,
        preferred_binding_id: None,
    });
    roundtrip_command(IpcCommand::Disconnect);
    roundtrip_command(IpcCommand::RestartEngine);
    roundtrip_command(IpcCommand::GetConfig);
    roundtrip_command(IpcCommand::GetRules);
    roundtrip_command(IpcCommand::UpdateSubscription);
    roundtrip_command(IpcCommand::DeleteSubscription);
    roundtrip_command(IpcCommand::InstallSubscription {
        source: SubscriptionSource::Url {
            url: "https://example.com/sub".to_string(),
        },
    });
    roundtrip_command(IpcCommand::InstallSubscription {
        source: SubscriptionSource::LocalFile {
            path: "/tmp/sub.txt".to_string(),
        },
    });
    roundtrip_command(IpcCommand::InstallSubscription {
        source: SubscriptionSource::Inline {
            body: "vless://uuid@example.com:443?type=tcp&security=none#t".to_string(),
        },
    });
    roundtrip_command(IpcCommand::SaveConfig {
        config: AppConfig::default(),
    });
    roundtrip_command(IpcCommand::SaveRules {
        whitelist: vec![WhitelistEntry::new("example.com", RuleKind::Domain)],
        bypass: vec![BypassEntry::new("10.0.0.0/8", RuleKind::Cidr)],
    });
    roundtrip_command(IpcCommand::PreviewXrayConfig {
        transport_tuning: None,
    });
    roundtrip_command(IpcCommand::PreviewXrayConfig {
        transport_tuning: Some(proxy_core::TransportTuningConfig::default()),
    });
    roundtrip_command(IpcCommand::SelectProfile {
        tag: "proxy-reality-1".to_string(),
    });
    roundtrip_command(IpcCommand::TailLogs {
        after_id: Some(42),
        limit: Some(100),
        sources: Some(vec![LogSource::Service, LogSource::Xray]),
        levels: Some(vec![LogLevel::Warn, LogLevel::Error]),
    });
}

#[test]
fn all_ipc_responses_roundtrip() {
    roundtrip_response(IpcResponse::Ok);
    roundtrip_response(IpcResponse::err(ProxyError::with_debug(
        IpcErrorKind::Internal,
        "test.code",
        "User visible message",
        "debug context",
    )));
    roundtrip_response(IpcResponse::Progress {
        progress: SubscriptionProgress {
            phase: SubscriptionProgressPhase::Applying,
            message: Some("Applying configuration".to_string()),
        },
    });
    roundtrip_response(IpcResponse::Config {
        config: AppConfig::default(),
    });
    roundtrip_response(IpcResponse::Rules {
        whitelist: vec![],
        bypass: vec![],
    });
    roundtrip_response(IpcResponse::Status {
        snapshot: proxy_core::StatusSnapshot::default(),
    });
    roundtrip_response(IpcResponse::Metrics {
        snapshot: RuntimeMetricsSnapshot {
            ping_ms: Some(18),
            ping_sampled_at: Some(1_700_000_000_000),
            rx_bytes_total: 4_096,
            tx_bytes_total: 2_048,
            rx_bps: Some(800),
            tx_bps: Some(400),
            sampled_at: 1_700_000_000_000,
            source: MetricsSource::XrayStats,
            stale: false,
            connected_since: Some(1_699_999_900_000),
            session_id: Some("sess-1".to_string()),
            seq: Some(2),
        },
    });
    roundtrip_response(IpcResponse::MetricsHistory {
        latest: RuntimeMetricsSnapshot {
            ping_ms: Some(18),
            ping_sampled_at: Some(1_700_000_000_000),
            rx_bytes_total: 4_096,
            tx_bytes_total: 2_048,
            rx_bps: Some(800),
            tx_bps: Some(400),
            sampled_at: 1_700_000_000_000,
            source: MetricsSource::XrayStats,
            stale: false,
            connected_since: Some(1_699_999_900_000),
            session_id: Some("sess-1".to_string()),
            seq: Some(2),
        },
        samples: vec![],
    });
    roundtrip_response(IpcResponse::TransportPaths {
        snapshot: proxy_core::telemetry::paths::TransportPathsSnapshot::default(),
    });
    let capabilities = aggregate_subscription_capabilities(
        vec![build_profile_descriptor_from_vless_params(
            "proxy-reality-1",
            "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com#Reality",
            "tcp",
            "reality",
            None,
            None,
            None,
            Some("sni.example.com"),
            None,
            None,
        )],
        Vec::new(),
    );
    roundtrip_response(IpcResponse::Subscription {
        metadata: proxy_core::SubscriptionMetadata {
            profile_count: capabilities.supported_profile_count,
            capabilities,
            ..Default::default()
        },
    });
    roundtrip_response(IpcResponse::XrayConfigPreview {
        config: serde_json::json!({"inbounds": []}),
        capabilities: SubscriptionCapabilities::default(),
        selected_profile_tag: None,
    });
    roundtrip_response(IpcResponse::LogTail {
        events: vec![LogEvent {
            id: 1,
            timestamp_ms: 1,
            level: LogLevel::Info,
            source: LogSource::Service,
            message: "ready".into(),
        }],
        next_cursor: Some(1),
    });
}

#[test]
fn error_response_preserves_ui_fields() {
    let error = ProxyError::with_debug(
        IpcErrorKind::InvalidInput,
        "validation.domain_invalid",
        "Invalid domain name",
        "entry-uuid",
    );
    let response = IpcResponse::err(error);
    let json = serde_json::to_string(&response).unwrap();
    let decoded: IpcResponse = serde_json::from_str(&json).unwrap();
    match decoded {
        IpcResponse::Error {
            kind,
            message,
            error,
        } => {
            assert_eq!(kind, IpcErrorKind::InvalidInput);
            assert_eq!(message, "Invalid domain name");
            assert_eq!(error.code, "validation.domain_invalid");
            assert_eq!(error.user_message, "Invalid domain name");
            assert_eq!(error.debug_context.as_deref(), Some("entry-uuid"));
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn connect_disconnect_commands_use_snake_case_tags() {
    let connect = serde_json::to_value(IpcCommand::Connect {
        mode: Some(ConnectionMode::Tunnel),
        allow_relay_fallback: None,
        preferred_binding_id: None,
    })
    .unwrap();
    assert_eq!(connect["command"], "connect");
    assert_eq!(connect["mode"], "tunnel");

    let disconnect = serde_json::to_value(IpcCommand::Disconnect).unwrap();
    assert_eq!(disconnect["command"], "disconnect");
}

#[test]
fn error_response_serializes_kind_and_message() {
    let response = IpcResponse::err_kind(
        IpcErrorKind::Unsupported,
        "Tunnel mode is not implemented yet",
    );
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["response"], "error");
    assert_eq!(json["kind"], "unsupported");
    assert_eq!(json["message"], "Tunnel mode is not implemented yet");
    let decoded: IpcResponse = serde_json::from_value(json).unwrap();
    match decoded {
        IpcResponse::Error { kind, message, .. } => {
            assert_eq!(kind, IpcErrorKind::Unsupported);
            assert_eq!(message, "Tunnel mode is not implemented yet");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn legacy_error_message_only_defaults_kind_to_internal() {
    let decoded: IpcResponse =
        serde_json::from_str(r#"{"response":"error","message":"legacy frame"}"#).unwrap();
    match decoded {
        IpcResponse::Error { kind, message, .. } => {
            assert_eq!(kind, IpcErrorKind::Internal);
            assert_eq!(message, "legacy frame");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}

#[test]
fn legacy_nested_error_without_kind_still_deserializes() {
    let decoded: IpcResponse = serde_json::from_str(
        r#"{"response":"error","error":{"code":"service.unavailable","user_message":"Service is not running"}}"#,
    )
    .unwrap();
    match decoded {
        IpcResponse::Error { kind, error, .. } => {
            assert_eq!(kind, IpcErrorKind::Internal);
            assert_eq!(error.code, "service.unavailable");
            assert_eq!(error.user_message, "Service is not running");
        }
        other => panic!("expected Error, got {other:?}"),
    }
}
