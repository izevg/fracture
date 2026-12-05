use proxy_core::telemetry::logs::LogTailRequest;
use proxy_core::{IpcCommand, IpcErrorKind, IpcResponse, LogLevel, LogSource, SubscriptionSource};

use crate::actor::ServiceHandle;
use crate::subscription::fetch::local_file_forbidden;
use crate::telemetry::log_buffer;
use crate::telemetry::metrics;
use crate::telemetry::paths;

/// Thin IPC dispatch: status/metrics from the watch cache; mutations go to the actor.
#[doc(hidden)]
pub async fn handle_command(
    handle: ServiceHandle,
    command: IpcCommand,
    peer: &proxy_ipc::PeerIdentity,
) -> Vec<IpcResponse> {
    handle_command_streaming(handle, command, peer, None).await
}

/// Same as [`handle_command`]; Install/Update progress frames go to `progress` as produced.
pub async fn handle_command_streaming(
    handle: ServiceHandle,
    command: IpcCommand,
    peer: &proxy_ipc::PeerIdentity,
    progress: Option<proxy_ipc::ProgressSink>,
) -> Vec<IpcResponse> {
    if command_requires_privilege(&command) && !peer.can_mutate() {
        return vec![IpcResponse::err_kind(
            IpcErrorKind::Unauthorized,
            "This command requires the interactive console user or an administrator",
        )];
    }

    if matches!(
        command,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::LocalFile { .. }
        }
    ) {
        return vec![IpcResponse::err(local_file_forbidden())];
    }

    match command {
        IpcCommand::GetStatus => vec![IpcResponse::Status {
            snapshot: handle.status(),
        }],
        IpcCommand::GetVkAuthStatus => vec![IpcResponse::VkAuthStatus {
            status: handle.vk_auth_status(),
        }],
        IpcCommand::TestVkTurnCredentials => crate::relay_auth::handle_test_vk_turn(&handle).await,
        IpcCommand::GetMetrics => metrics::handle_get_metrics(&handle).await,
        IpcCommand::GetMetricsHistory => metrics::handle_get_metrics_history(&handle).await,
        IpcCommand::GetTransportPaths {
            allow_relay_fallback,
        } => paths::handle_get_transport_paths(&handle, allow_relay_fallback).await,
        IpcCommand::CompareTransportPaths {
            allow_relay_fallback,
        } => paths::handle_compare_transport_paths(&handle, allow_relay_fallback).await,
        IpcCommand::TailLogs {
            after_id,
            limit,
            sources,
            levels,
        } => handle_tail_logs(handle, after_id, limit, sources, levels).await,
        other => {
            handle
                .call_with_progress(other, peer.clone(), progress)
                .await
        }
    }
}

fn command_requires_privilege(command: &IpcCommand) -> bool {
    !matches!(command, IpcCommand::GetStatus)
}

async fn handle_tail_logs(
    handle: ServiceHandle,
    after_id: Option<u64>,
    limit: Option<u32>,
    sources: Option<Vec<LogSource>>,
    levels: Option<Vec<LogLevel>>,
) -> Vec<IpcResponse> {
    let limit = limit.unwrap_or(200).min(500);
    let request = LogTailRequest {
        after_id,
        limit,
        sources: sources.clone(),
        levels,
    };
    let include_xray_file = sources
        .as_ref()
        .map(|list| list.is_empty() || list.contains(&LogSource::Xray))
        .unwrap_or(true);
    if include_xray_file {
        log_buffer::ingest_xray_file_async(handle.xray_error_log_path().clone()).await;
    }
    let response = log_buffer::global().tail(request);
    vec![IpcResponse::LogTail {
        events: response.events,
        next_cursor: response.next_cursor,
    }]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::actor;
    use crate::runtime::engine::XrayEngine;
    use crate::state::InnerState;
    use proxy_core::{
        AppConfig, BypassEntry, ConnectionMode, RuleKind, SubscriptionProgressPhase,
        SubscriptionSource, WhitelistEntry,
    };
    use proxy_ipc::{handle_connection_streaming, read_frame, write_frame, PeerIdentity};
    use std::fs;
    use std::path::PathBuf;
    use uuid::Uuid;

    const SAMPLE_VLESS: &str =
        "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

    fn mock_xray_bin() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
    }

    async fn test_handle() -> (tempfile::TempDir, ServiceHandle) {
        let port = crate::test_ports::reserve_inbound()
            .await
            .local_addr()
            .expect("inbound addr")
            .port();
        test_handle_with(port, None).await
    }

    async fn test_handle_on(local_port: u16) -> (tempfile::TempDir, ServiceHandle) {
        test_handle_with(local_port, None).await
    }

    /// Strategies accept every mode regardless of host OS.
    async fn test_handle_all_modes() -> (tempfile::TempDir, ServiceHandle) {
        let port = crate::test_ports::reserve_inbound()
            .await
            .local_addr()
            .expect("inbound addr")
            .port();
        test_handle_all_modes_on(port).await
    }

    async fn test_handle_all_modes_on(local_port: u16) -> (tempfile::TempDir, ServiceHandle) {
        test_handle_with(
            local_port,
            Some(vec![ConnectionMode::Proxy, ConnectionMode::Tunnel]),
        )
        .await
    }

    /// `supported: None` keeps the host platform's real support set.
    async fn test_handle_with(
        local_port: u16,
        supported: Option<Vec<ConnectionMode>>,
    ) -> (tempfile::TempDir, ServiceHandle) {
        use crate::strategy::default_strategy_factory;
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.toml");
        let xray_config_path = dir.path().join("xray-config.json");
        let config = AppConfig {
            xray_config_path: Some(xray_config_path.to_string_lossy().into_owned()),
            managed_network_services: Vec::new(),
            local_port,
            ..Default::default()
        };

        let engine = XrayEngine::new(mock_xray_bin(), xray_config_path);
        let mut inner =
            InnerState::with_paths(config, config_path, engine, dir.path().join("state"));
        inner.xray_error_log_path = dir.path().join("xray-error.log");
        inner.set_adapter(std::sync::Arc::new(TestNoopAdapter));
        inner.set_egress_gate(std::sync::Arc::new(PassingGate));
        if let Some(modes) = supported {
            let factory = default_strategy_factory(proxy_os::TunnelDnsBackend::default());
            inner.set_strategy_factory(std::sync::Arc::new(move |holder, active| {
                factory(holder, active).with_supported(modes.clone())
            }));
        }
        let handle = actor::spawn(inner).await;
        (dir, handle)
    }

    struct PassingGate;

    impl crate::connect::EgressGate for PassingGate {
        fn check(
            &self,
            _port: u16,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = crate::connect::EgressOutcome> + Send>,
        > {
            Box::pin(async { crate::connect::EgressOutcome::pass() })
        }
    }

    struct TestNoopAdapter;

    impl proxy_os::model::adapter::SystemProxyAdapter for TestNoopAdapter {
        fn enable(
            &self,
            _host: &str,
            _port: u16,
            _bypass: &[String],
        ) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }
        fn disable(&self) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }
        fn status(
            &self,
        ) -> Result<proxy_os::model::adapter::ProxyStatusReport, proxy_os::OsProxyError> {
            Ok(proxy_os::model::adapter::ProxyStatusReport::disabled(&[]))
        }
        fn snapshot(
            &self,
        ) -> Result<proxy_os::model::snapshot::ProxySnapshot, proxy_os::OsProxyError> {
            Ok(proxy_os::model::snapshot::ProxySnapshot {
                http: proxy_os::model::snapshot::ProxyEndpointSnapshot::disabled(),
                https: proxy_os::model::snapshot::ProxyEndpointSnapshot::disabled(),
                socks: proxy_os::model::snapshot::ProxyEndpointSnapshot::disabled(),
                bypass: Vec::new(),
                managed_services: None,
                wininet: None,
                winhttp: None,
            })
        }
        fn restore(
            &self,
            _snapshot: &proxy_os::model::snapshot::ProxySnapshot,
        ) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn restore_and_forget(
            &self,
            _snapshot: &proxy_os::model::snapshot::ProxySnapshot,
        ) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }
    }

    fn inline_sample() -> SubscriptionSource {
        SubscriptionSource::Inline {
            body: SAMPLE_VLESS.to_string(),
        }
    }

    async fn ipc_exchange(handle: ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
        ipc_exchange_as(handle, command, PeerIdentity::privileged_test()).await
    }

    async fn ipc_exchange_as(
        handle: ServiceHandle,
        command: IpcCommand,
        peer: PeerIdentity,
    ) -> Vec<IpcResponse> {
        let (client_io, server_io) = tokio::io::duplex(64 * 1024);

        let server_task = tokio::spawn(async move {
            handle_connection_streaming(server_io, move |cmd, sink| {
                let handle = handle.clone();
                let peer = peer.clone();
                async move { handle_command_streaming(handle, cmd, &peer, Some(sink)).await }
            })
            .await
            .expect("connection handler");
        });

        let mut client = client_io;
        write_frame(
            &mut client,
            &serde_json::to_vec(&command).expect("serialize command"),
        )
        .await
        .expect("write command");

        let mut responses = Vec::new();
        loop {
            let payload = read_frame(&mut client).await.expect("read response");
            let response: IpcResponse = serde_json::from_slice(&payload).expect("deserialize");
            let terminal = !matches!(response, IpcResponse::Progress { .. });
            responses.push(response);
            if terminal {
                break;
            }
        }

        drop(client);
        server_task.await.expect("server task");
        responses
    }

    #[tokio::test]
    async fn get_config_roundtrip_via_duplex() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(handle, IpcCommand::GetConfig).await;
        assert!(matches!(responses.last(), Some(IpcResponse::Config { .. })));
    }

    #[tokio::test]
    async fn save_rules_rejects_invalid_whitelist_entry() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(
            handle,
            IpcCommand::SaveRules {
                whitelist: vec![WhitelistEntry {
                    id: Uuid::new_v4(),
                    enabled: true,
                    comment: None,
                    value: String::new(),
                    kind: RuleKind::Domain,
                }],
                bypass: Vec::new(),
            },
        )
        .await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "validation.domain_empty");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_subscription_streams_progress_phases() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(
            handle,
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        let phases: Vec<_> = responses
            .iter()
            .filter_map(|response| match response {
                IpcResponse::Progress { progress } => Some(progress.phase.clone()),
                _ => None,
            })
            .collect();
        assert!(phases.contains(&SubscriptionProgressPhase::Downloading));
        assert!(phases.contains(&SubscriptionProgressPhase::Done));
        assert!(matches!(
            responses.last(),
            Some(IpcResponse::Subscription { .. })
        ));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_rules_triggers_regen_when_subscription_set() {
        let (_dir, handle) = test_handle().await;
        let install = ipc_exchange(
            handle.clone(),
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        assert!(matches!(
            install.last(),
            Some(IpcResponse::Subscription { .. })
        ));

        let first = handle
            .with_state(|state| fs::read_to_string(&state.xray_config_path).expect("read"))
            .await;

        let _ = ipc_exchange(
            handle.clone(),
            IpcCommand::SaveRules {
                whitelist: vec![WhitelistEntry {
                    id: Uuid::new_v4(),
                    enabled: true,
                    comment: None,
                    value: "example.org".to_string(),
                    kind: RuleKind::Domain,
                }],
                bypass: Vec::new(),
            },
        )
        .await;

        let second = handle
            .with_state(|state| fs::read_to_string(&state.xray_config_path).expect("read"))
            .await;
        assert_ne!(first, second);
        assert!(second.contains("example.org"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn get_status_reflects_engine_after_enable() {
        let listener = crate::test_ports::reserve_inbound().await;
        let port = listener.local_addr().expect("inbound addr").port();
        let (_dir, handle) = test_handle_all_modes_on(port).await;
        let install_responses = ipc_exchange(
            handle.clone(),
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        assert!(matches!(
            install_responses.last(),
            Some(IpcResponse::Subscription { .. })
        ));

        let status_before = ipc_exchange(handle.clone(), IpcCommand::GetStatus).await;
        match &status_before[0] {
            IpcResponse::Status { snapshot } => {
                assert!(
                    !snapshot.engine.running,
                    "install while disconnected must not mark engine running"
                );
            }
            other => panic!("expected Status, got {other:?}"),
        }

        let enable_responses = ipc_exchange(handle.clone(), IpcCommand::EnableProxy).await;
        assert!(
            matches!(enable_responses.last(), Some(IpcResponse::Ok)),
            "enable: {enable_responses:?}"
        );

        let status_responses = ipc_exchange(handle, IpcCommand::GetStatus).await;
        match &status_responses[0] {
            IpcResponse::Status { snapshot } => {
                assert!(snapshot.engine.running);
                assert!(snapshot.proxy.enabled);
            }
            other => panic!("expected Status, got {other:?}"),
        }
        drop(listener);
    }

    #[tokio::test]
    async fn restart_engine_requires_config_file() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(handle, IpcCommand::RestartEngine).await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "config.not_found");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn get_rules_returns_persisted_rules() {
        let (_dir, handle) = test_handle().await;
        let whitelist = vec![WhitelistEntry {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: "example.com".to_string(),
            kind: RuleKind::Domain,
        }];
        let bypass = vec![BypassEntry {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: "10.0.0.0/8".to_string(),
            kind: RuleKind::Cidr,
        }];

        let save_responses = ipc_exchange(
            handle.clone(),
            IpcCommand::SaveRules {
                whitelist: whitelist.clone(),
                bypass: bypass.clone(),
            },
        )
        .await;
        assert!(matches!(save_responses.last(), Some(IpcResponse::Ok)));

        let responses = ipc_exchange(handle, IpcCommand::GetRules).await;
        match &responses[0] {
            IpcResponse::Rules {
                whitelist: got_w,
                bypass: got_b,
            } => {
                assert_eq!(got_w, &whitelist);
                assert_eq!(got_b, &bypass);
            }
            other => panic!("expected Rules, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_rules_preserves_config_on_regen_validation_failure() {
        let (dir, handle) = test_handle().await;
        let install_responses = ipc_exchange(
            handle.clone(),
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        assert!(matches!(
            install_responses.last(),
            Some(IpcResponse::Subscription { .. })
        ));

        let (existing_rules, existing_xray_path, existing_xray) = handle
            .with_state(|state| {
                (
                    state.config.whitelist.clone(),
                    state.xray_config_path.clone(),
                    fs::read_to_string(&state.xray_config_path).expect("read xray config"),
                )
            })
            .await;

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

        handle
            .with_state(move |state| {
                state.xray_engine = XrayEngine::new(failing_bin, existing_xray_path);
            })
            .await;

        let responses = ipc_exchange(
            handle.clone(),
            IpcCommand::SaveRules {
                whitelist: vec![WhitelistEntry {
                    id: Uuid::new_v4(),
                    enabled: true,
                    comment: Some("test".to_string()),
                    value: "example.org".to_string(),
                    kind: RuleKind::Domain,
                }],
                bypass: Vec::new(),
            },
        )
        .await;

        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "xray.validation_failed");
            }
            other => panic!("expected Error, got {other:?}"),
        }

        let (whitelist, kept) = handle
            .with_state(|state| {
                (
                    state.config.whitelist.clone(),
                    fs::read_to_string(&state.xray_config_path).expect("read kept xray config"),
                )
            })
            .await;
        assert_eq!(whitelist, existing_rules);
        assert_eq!(kept, existing_xray);
    }

    #[tokio::test]
    async fn save_config_rejects_invalid_whitelist() {
        let (_dir, handle) = test_handle().await;
        let mut config = handle.with_state(|state| state.config.clone()).await;
        config.whitelist = vec![WhitelistEntry {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: String::new(),
            kind: RuleKind::Domain,
        }];
        let responses = ipc_exchange(handle, IpcCommand::SaveConfig { config }).await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "validation.domain_empty");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn save_config_rejects_tuning_without_subscription() {
        let (_dir, handle) = test_handle().await;
        let mut config = handle.with_state(|state| state.config.clone()).await;
        config.transport_tuning = proxy_core::TransportTuningConfig {
            profile: proxy_core::xray::tuning::TransportTuningProfile::Conservative,
            custom_overlay: None,
        };
        let responses = ipc_exchange(handle, IpcCommand::SaveConfig { config }).await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "tuning.subscription_required");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn update_subscription_without_source_returns_not_installed() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(handle, IpcCommand::UpdateSubscription).await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "subscription.not_installed");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_config_rejects_invalid_selected_profile_tag() {
        let (_dir, handle) = test_handle().await;
        let install_responses = ipc_exchange(
            handle.clone(),
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        assert!(matches!(
            install_responses.last(),
            Some(IpcResponse::Subscription { .. })
        ));

        let mut config = handle.with_state(|state| state.config.clone()).await;
        config.selected_profile_tag = Some("proxy-nonexistent-1".to_string());
        let responses = ipc_exchange(handle, IpcCommand::SaveConfig { config }).await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "profile.not_found");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_config_preserves_subscription_source_when_ui_omits_redacted_source() {
        let (_dir, handle) = test_handle().await;
        let install_responses = ipc_exchange(
            handle.clone(),
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        assert!(matches!(
            install_responses.last(),
            Some(IpcResponse::Subscription { .. })
        ));

        let mut config = handle.with_state(|state| state.config.clone()).await;
        config.subscription_source = None;
        config.selected_profile_tag = Some("proxy-reality-1".to_string());
        let responses = ipc_exchange(handle.clone(), IpcCommand::SaveConfig { config }).await;
        assert!(matches!(responses.last(), Some(IpcResponse::Ok)));

        handle
            .with_state(|state| {
                assert!(state.config.subscription_source.is_some());
                assert_eq!(
                    state.config.selected_profile_tag.as_deref(),
                    Some("proxy-reality-1")
                );
            })
            .await;
    }

    #[tokio::test]
    async fn save_config_rejects_profile_tag_without_subscription() {
        let (_dir, handle) = test_handle().await;
        let mut config = handle.with_state(|state| state.config.clone()).await;
        config.selected_profile_tag = Some("proxy-reality-1".to_string());
        let responses = ipc_exchange(handle, IpcCommand::SaveConfig { config }).await;
        match &responses[0] {
            IpcResponse::Error { error, .. } => {
                assert_eq!(error.code, "profile.no_subscription");
            }
            other => panic!("expected Error, got {other:?}"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn delete_subscription_clears_active_subscription_without_ghost_connected() {
        let (_dir, handle) = test_handle().await;
        let install_responses = ipc_exchange(
            handle.clone(),
            IpcCommand::InstallSubscription {
                source: inline_sample(),
            },
        )
        .await;
        assert!(matches!(
            install_responses.last(),
            Some(IpcResponse::Subscription { .. })
        ));

        let delete_responses = ipc_exchange(handle.clone(), IpcCommand::DeleteSubscription).await;
        assert!(
            matches!(delete_responses[0], IpcResponse::Ok),
            "delete failed: {delete_responses:?}"
        );

        handle
            .with_state(|state| {
                assert!(state.config.subscription_source.is_none());
                assert_eq!(
                    state.config.subscription_metadata,
                    proxy_core::SubscriptionMetadata::default()
                );
                assert!(!state.xray_engine.is_running());
                assert!(!state.xray_config_path.exists());
                assert!(state.last_error.is_none());
            })
            .await;

        let status_responses = ipc_exchange(handle, IpcCommand::GetStatus).await;
        match &status_responses[0] {
            IpcResponse::Status { snapshot } => {
                assert!(!snapshot.engine.running);
                assert_eq!(
                    snapshot.service.subscription,
                    proxy_core::SubscriptionMetadata::default()
                );
            }
            other => panic!("expected Status, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn delete_subscription_without_install_is_idempotent() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(handle.clone(), IpcCommand::DeleteSubscription).await;
        assert!(matches!(responses[0], IpcResponse::Ok));
        handle
            .with_state(|state| {
                assert!(state.config.subscription_source.is_none());
                assert!(!state.xray_engine.is_running());
                assert!(state.last_error.is_none());
            })
            .await;
    }

    #[tokio::test]
    async fn tail_logs_returns_events_after_cursor() {
        let (_dir, handle) = test_handle().await;
        let cursor_before = crate::telemetry::log_buffer::global()
            .tail(proxy_core::telemetry::logs::LogTailRequest::default())
            .next_cursor;
        crate::telemetry::log_buffer::global().append(
            LogLevel::Info,
            LogSource::Service,
            "tail logs contract event",
        );
        let responses = ipc_exchange(
            handle,
            IpcCommand::TailLogs {
                after_id: cursor_before,
                limit: Some(50),
                sources: Some(vec![LogSource::Service]),
                levels: Some(vec![LogLevel::Info]),
            },
        )
        .await;
        match &responses[0] {
            IpcResponse::LogTail {
                events,
                next_cursor,
            } => {
                assert!(!events.is_empty());
                assert!(events
                    .iter()
                    .any(|event| event.message.contains("tail logs contract event")));
                assert_eq!(next_cursor, &events.last().map(|event| event.id));
            }
            other => panic!("expected LogTail, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn tail_logs_ingests_xray_file_when_xray_source_selected() {
        let (_dir, handle) = test_handle().await;
        let xray_log = handle.xray_error_log_path().clone();
        if let Some(parent) = xray_log.parent() {
            fs::create_dir_all(parent).expect("create log dir");
        }
        let marker = "xray-source-ingest-marker";
        fs::write(&xray_log, format!("[Info] {marker}\n")).expect("write xray log");

        let cursor_before = crate::telemetry::log_buffer::global()
            .tail(proxy_core::telemetry::logs::LogTailRequest::default())
            .next_cursor;
        let responses = ipc_exchange(
            handle,
            IpcCommand::TailLogs {
                after_id: cursor_before,
                limit: Some(50),
                sources: Some(vec![LogSource::Xray]),
                levels: None,
            },
        )
        .await;
        match &responses[0] {
            IpcResponse::LogTail { events, .. } => {
                assert!(
                    events.iter().any(|event| event.message.contains(marker)),
                    "expected Xray log file marker {marker} in {events:?}"
                );
            }
            other => panic!("expected LogTail, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn get_metrics_returns_snapshot_payload() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(handle, IpcCommand::GetMetrics).await;
        match &responses[0] {
            IpcResponse::Metrics { snapshot } => {
                assert!(snapshot.sampled_at >= 0);
            }
            other => panic!("expected Metrics, got {other:?}"),
        }
    }

    fn response_tag(response: &IpcResponse) -> &'static str {
        match response {
            IpcResponse::Ok => "ok",
            IpcResponse::Error { .. } => "error",
            IpcResponse::Status { .. } => "status",
            IpcResponse::Metrics { .. } => "metrics",
            IpcResponse::MetricsHistory { .. } => "metrics_history",
            IpcResponse::TransportPaths { .. } => "transport_paths",
            IpcResponse::Config { .. } => "config",
            IpcResponse::Rules { .. } => "rules",
            IpcResponse::Subscription { .. } => "subscription",
            IpcResponse::Progress { .. } => "progress",
            IpcResponse::XrayConfigPreview { .. } => "xray_config_preview",
            IpcResponse::LogTail { .. } => "log_tail",
            IpcResponse::VkAuthStatus { .. } => "vk_auth_status",
            IpcResponse::VkTurnTest { .. } => "vk_turn_test",
        }
    }

    #[tokio::test]
    async fn connect_proxy_and_none_use_enable_path() {
        // A never-listening inbound is restarted by the supervisor, not failed,
        // so give the mock xray something to connect to.
        let inbound = crate::test_ports::reserve_inbound().await;
        let port = inbound.local_addr().expect("addr").port();
        let (_dir, handle) = test_handle_on(port).await;
        let via_alias = ipc_exchange(handle.clone(), IpcCommand::EnableProxy).await;
        let via_connect = ipc_exchange(
            handle.clone(),
            IpcCommand::Connect {
                mode: Some(ConnectionMode::Proxy),
                allow_relay_fallback: None,
                preferred_binding_id: None,
            },
        )
        .await;
        let via_default = ipc_exchange(
            handle,
            IpcCommand::Connect {
                mode: None,
                allow_relay_fallback: None,
                preferred_binding_id: None,
            },
        )
        .await;
        assert_eq!(response_tag(&via_alias[0]), response_tag(&via_connect[0]));
        assert_eq!(response_tag(&via_connect[0]), response_tag(&via_default[0]));
    }

    #[tokio::test]
    async fn connect_tunnel_without_subscription_is_not_found_and_touches_nothing() {
        let (_dir, handle) = test_handle_all_modes().await;
        let responses = ipc_exchange(
            handle.clone(),
            IpcCommand::Connect {
                mode: Some(ConnectionMode::Tunnel),
                allow_relay_fallback: None,
                preferred_binding_id: None,
            },
        )
        .await;
        match &responses[0] {
            IpcResponse::Error { kind, .. } => assert_eq!(*kind, IpcErrorKind::NotFound),
            other => panic!("expected Error, got {other:?}"),
        }
        let status = handle.status();
        assert_eq!(status.mode, ConnectionMode::Tunnel);
        assert!(status.tunnel.is_none());
    }

    #[tokio::test]
    async fn disconnect_matches_disable_proxy_shape() {
        let (_dir, handle) = test_handle().await;
        let disable = ipc_exchange(handle.clone(), IpcCommand::DisableProxy).await;
        let disconnect = ipc_exchange(handle, IpcCommand::Disconnect).await;
        assert_eq!(response_tag(&disable[0]), response_tag(&disconnect[0]));
    }

    #[tokio::test]
    async fn status_snapshot_has_seq_and_generated_at() {
        let (_dir, handle) = test_handle().await;
        let first = ipc_exchange(handle.clone(), IpcCommand::GetStatus).await;
        let second = ipc_exchange(handle, IpcCommand::GetStatus).await;
        match (&first[0], &second[0]) {
            (IpcResponse::Status { snapshot: a }, IpcResponse::Status { snapshot: b }) => {
                assert_eq!(a.mode, ConnectionMode::Proxy);
                assert!(a.tunnel.is_none());
                assert!(a.seq >= 1);
                assert_eq!(a.seq, b.seq);
                assert!(a.generated_at_ms > 0);
            }
            other => panic!("expected Status pair, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn unprivileged_peer_can_only_get_status() {
        let (_dir, handle) = test_handle().await;
        let peer = PeerIdentity::unprivileged_test();
        let status = ipc_exchange_as(handle.clone(), IpcCommand::GetStatus, peer.clone()).await;
        assert!(matches!(status[0], IpcResponse::Status { .. }));

        for command in [
            IpcCommand::GetConfig,
            IpcCommand::GetMetrics,
            IpcCommand::EnableProxy,
            IpcCommand::SaveConfig {
                config: AppConfig::default(),
            },
        ] {
            let responses = ipc_exchange_as(handle.clone(), command, peer.clone()).await;
            match &responses[0] {
                IpcResponse::Error { kind, .. } => {
                    assert_eq!(*kind, IpcErrorKind::Unauthorized);
                }
                other => panic!("expected unauthorized, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn save_config_keeps_server_paths_when_client_sends_attacker_paths() {
        let (_dir, handle) = test_handle().await;
        let server_paths = handle
            .with_state(|state| {
                (
                    state.config.xray_config_path.clone(),
                    state.config.subscription_url_path.clone(),
                )
            })
            .await;

        let attacker = AppConfig {
            xray_config_path: Some("/tmp/fracture-pwned-xray.json".to_string()),
            subscription_url_path: Some("/tmp/fracture-pwned-sub".to_string()),
            ..Default::default()
        };
        let responses =
            ipc_exchange(handle.clone(), IpcCommand::SaveConfig { config: attacker }).await;
        assert!(matches!(responses.last(), Some(IpcResponse::Ok)));

        handle
            .with_state(move |state| {
                assert_eq!(state.config.xray_config_path, server_paths.0);
                assert_eq!(state.config.subscription_url_path, server_paths.1);
            })
            .await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn save_config_drops_client_local_file_source() {
        let (_dir, handle) = test_handle().await;
        handle
            .with_state(|state| {
                state.config.subscription_source = Some(inline_sample());
            })
            .await;

        let attacker = AppConfig {
            subscription_source: Some(SubscriptionSource::LocalFile {
                path: "/etc/passwd".to_string(),
            }),
            ..Default::default()
        };
        let responses =
            ipc_exchange(handle.clone(), IpcCommand::SaveConfig { config: attacker }).await;
        assert!(matches!(responses.last(), Some(IpcResponse::Ok)));
        handle
            .with_state(|state| {
                assert_eq!(state.config.subscription_source, Some(inline_sample()));
            })
            .await;
    }

    #[tokio::test]
    async fn install_subscription_rejects_local_file_over_ipc() {
        let (_dir, handle) = test_handle().await;
        let responses = ipc_exchange(
            handle,
            IpcCommand::InstallSubscription {
                source: SubscriptionSource::LocalFile {
                    path: "/etc/passwd".to_string(),
                },
            },
        )
        .await;
        match responses.last() {
            Some(IpcResponse::Error { kind, error, .. }) => {
                assert_eq!(*kind, IpcErrorKind::InvalidInput);
                assert_eq!(error.code, "subscription.local_file_forbidden");
            }
            other => panic!("expected local-file rejection, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn vk_auth_ipc_roundtrip_and_peer_authorization() {
        let (_dir, handle) = test_handle().await;

        let initial = ipc_exchange(handle.clone(), IpcCommand::GetVkAuthStatus).await;
        match &initial[0] {
            IpcResponse::VkAuthStatus { status } => {
                assert!(!status.connected);
                assert!(status.user_id.is_none());
            }
            other => panic!("expected VkAuthStatus, got {other:?}"),
        }

        let unprivileged = PeerIdentity::unprivileged_test();
        for command in [
            IpcCommand::GetVkAuthStatus,
            IpcCommand::SaveVkAuthToken {
                access_token: "vk1.a.test_token".to_string(),
                user_id: Some("999".to_string()),
                expires_in_secs: Some(86_400),
            },
            IpcCommand::ClearVkAuthToken,
            IpcCommand::TestVkTurnCredentials,
        ] {
            let denied = ipc_exchange_as(handle.clone(), command, unprivileged.clone()).await;
            assert!(matches!(
                denied[0],
                IpcResponse::Error {
                    kind: IpcErrorKind::Unauthorized,
                    ..
                }
            ));
        }

        let saved = ipc_exchange(
            handle.clone(),
            IpcCommand::SaveVkAuthToken {
                access_token: "vk1.a.valid_test_token".to_string(),
                user_id: Some("123456".to_string()),
                expires_in_secs: Some(86_400),
            },
        )
        .await;
        match &saved[0] {
            IpcResponse::VkAuthStatus { status } => {
                assert!(status.connected);
                assert_eq!(status.user_id.as_deref(), Some("123456"));
                assert!(status.expires_at.is_some());
            }
            other => panic!("expected VkAuthStatus after save, got {other:?}"),
        }

        let cleared = ipc_exchange(handle.clone(), IpcCommand::ClearVkAuthToken).await;
        match &cleared[0] {
            IpcResponse::VkAuthStatus { status } => {
                assert!(!status.connected);
                assert!(status.user_id.is_none());
            }
            other => panic!("expected disconnected VkAuthStatus after clear, got {other:?}"),
        }
    }
}
