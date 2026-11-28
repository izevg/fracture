//! Fetch-once contract: only Install/Update (and the upgrade path with a missing cache)
//! touch the network; config/preview/profile/rules paths build from the persisted cache.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use proxy_core::{AppConfig, IpcCommand, IpcResponse, SubscriptionSource, TransportTuningConfig};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::ipc::handler::handle_command;
use proxy_service::state::InnerState;
use proxy_service::subscription::cache;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

const SAMPLE_VLESS: &str =
    "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

struct NoopAdapter;

impl SystemProxyAdapter for NoopAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        Ok(())
    }
    fn disable(&self) -> Result<(), OsProxyError> {
        Ok(())
    }
    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        Ok(ProxyStatusReport::disabled(&[]))
    }
    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        Ok(ProxySnapshot {
            http: ProxyEndpointSnapshot::disabled(),
            https: ProxyEndpointSnapshot::disabled(),
            socks: ProxyEndpointSnapshot::disabled(),
            bypass: Vec::new(),
            managed_services: None,
            wininet: None,
            winhttp: None,
        })
    }
    fn restore(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        Ok(())
    }
}

/// Serves `SAMPLE_VLESS` over HTTP and counts requests.
async fn spawn_subscription_server() -> (String, Arc<AtomicUsize>) {
    spawn_server_with_body(SAMPLE_VLESS).await
}

async fn spawn_server_with_body(body: &'static str) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let url = format!("http://{}/sub", listener.local_addr().expect("addr"));
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&hits);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = socket.read(&mut buf).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (url, hits)
}

async fn spawn_service() -> (tempfile::TempDir, ServiceHandle) {
    let mock = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/fixtures/mock-xray.sh");
    // No process env: tests run in parallel threads; inject xray and state dir per InnerState.
    let dir = tempfile::tempdir().expect("tempdir");
    let config = AppConfig {
        local_port: crate::support::free_port().await,
        xray_config_path: Some(
            dir.path()
                .join("xray-config.json")
                .to_string_lossy()
                .into_owned(),
        ),
        managed_network_services: Vec::new(),
        ..Default::default()
    };
    let engine = crate::support::engine(mock, &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.path().join("config.toml"),
        engine,
        dir.path().join("state"),
    );
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    inner.set_adapter(Arc::new(NoopAdapter));
    let handle = actor::spawn(inner).await;
    (dir, handle)
}

async fn call(handle: &ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
    handle_command(handle.clone(), command, &PeerIdentity::privileged_test()).await
}

fn expect_ok(label: &str, responses: &[IpcResponse]) {
    assert!(
        !matches!(responses.last(), Some(IpcResponse::Error { .. }) | None),
        "{label} failed: {responses:?}"
    );
}

async fn current_config(handle: &ServiceHandle) -> AppConfig {
    match call(handle, IpcCommand::GetConfig).await.pop() {
        Some(IpcResponse::Config { config }) => config,
        other => panic!("expected Config, got {other:?}"),
    }
}

async fn save_with_port(handle: &ServiceHandle, port: u16) {
    let mut config = current_config(handle).await;
    config.local_port = port;
    expect_ok(
        "SaveConfig",
        &call(handle, IpcCommand::SaveConfig { config }).await,
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[allow(clippy::too_many_lines)]
async fn network_is_touched_only_by_install_update_and_missing_cache() {
    let (url, hits) = spawn_subscription_server().await;
    let (_dir, handle) = spawn_service().await;
    let hits_now = || hits.load(Ordering::SeqCst);

    // Install = exactly one fetch; cache persisted.
    let install = call(
        &handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Url { url },
        },
    )
    .await;
    expect_ok("InstallSubscription", &install);
    assert_eq!(hits_now(), 1, "install fetches once");
    let cache_file = handle
        .with_state(|state| cache::cache_path(&state.state_dir))
        .await;
    assert!(cache_file.exists(), "subscription-cache.json persisted");
    let persisted = std::fs::read_to_string(&cache_file).expect("read cache");
    assert!(persisted.contains("fetched_at") && persisted.contains("source_fingerprint"));

    // SaveConfig x3, Preview x3, SelectProfile, SaveRules: zero additional fetches.
    for port in [18_772, 18_773, 18_774] {
        save_with_port(&handle, port).await;
    }
    for _ in 0..3 {
        let preview = call(
            &handle,
            IpcCommand::PreviewXrayConfig {
                transport_tuning: Some(TransportTuningConfig::default()),
            },
        )
        .await;
        assert!(
            matches!(preview.last(), Some(IpcResponse::XrayConfigPreview { .. })),
            "{preview:?}"
        );
    }
    let tag = current_config(&handle)
        .await
        .selected_profile_tag
        .expect("selected tag after install");
    expect_ok(
        "SelectProfile",
        &call(&handle, IpcCommand::SelectProfile { tag }).await,
    );
    expect_ok(
        "SaveRules",
        &call(
            &handle,
            IpcCommand::SaveRules {
                whitelist: Vec::new(),
                bypass: Vec::new(),
            },
        )
        .await,
    );
    // Force the regeneration path: without telemetry RestartEngine rebuilds the
    // xray config, which must come from the cache and not the network.
    let xray_path = handle
        .with_state(|state| state.xray_config_path.clone())
        .await;
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&xray_path).expect("xray config"))
            .expect("json");
    value.as_object_mut().expect("object").remove("metrics");
    std::fs::write(&xray_path, serde_json::to_vec(&value).unwrap()).unwrap();
    expect_ok(
        "RestartEngine",
        &call(&handle, IpcCommand::RestartEngine).await,
    );
    let regenerated: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&xray_path).expect("xray config"))
            .expect("json");
    assert!(
        regenerated.get("metrics").is_some(),
        "RestartEngine must have regenerated the config"
    );
    assert_eq!(hits_now(), 1, "cache-only paths must not fetch");

    // Update = +1.
    expect_ok(
        "UpdateSubscription",
        &call(&handle, IpcCommand::UpdateSubscription).await,
    );
    assert_eq!(hits_now(), 2, "update fetches once");

    // Upgrade path: source configured, cache missing -> one fetch, then cached.
    handle.with_state(cache::clear).await;
    save_with_port(&handle, 18_775).await;
    assert_eq!(hits_now(), 3, "missing cache costs one fetch");
    save_with_port(&handle, 18_776).await;
    let _ = call(
        &handle,
        IpcCommand::PreviewXrayConfig {
            transport_tuning: None,
        },
    )
    .await;
    assert_eq!(hits_now(), 3, "cache re-populated; no further fetches");
}

async fn install_url(handle: &ServiceHandle, url: &str) {
    expect_ok(
        "InstallSubscription",
        &call(
            handle,
            IpcCommand::InstallSubscription {
                source: SubscriptionSource::Url { url: url.into() },
            },
        )
        .await,
    );
}

async fn preview(handle: &ServiceHandle) -> Vec<IpcResponse> {
    call(
        handle,
        IpcCommand::PreviewXrayConfig {
            transport_tuning: None,
        },
    )
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn save_config_cannot_change_the_subscription_source() {
    let (url, hits) = spawn_subscription_server().await;
    let (_dir, handle) = spawn_service().await;
    install_url(&handle, &url).await;
    assert_eq!(hits.load(Ordering::SeqCst), 1);
    let config_path = handle.with_state(|state| state.config_path.clone()).await;
    let on_disk_before = std::fs::read(&config_path).expect("config on disk");

    let mut config = current_config(&handle).await;
    let original_port = config.local_port;
    config.subscription_source = Some(SubscriptionSource::Url {
        url: "http://other.invalid/sub".into(),
    });
    config.local_port = if original_port == 1 {
        2
    } else {
        original_port - 1
    };
    let responses = call(&handle, IpcCommand::SaveConfig { config }).await;

    match responses.last() {
        Some(IpcResponse::Error { error, .. }) => {
            assert_eq!(error.code, "subscription.source_change_requires_install");
            assert_eq!(error.kind, proxy_core::IpcErrorKind::InvalidInput);
        }
        other => panic!("expected source change error, got {other:?}"),
    }
    assert_eq!(std::fs::read(&config_path).unwrap(), on_disk_before);
    assert_eq!(hits.load(Ordering::SeqCst), 1, "rejected before any fetch");
    let (source, port) = handle
        .with_state(|state| {
            (
                state.config.subscription_source.clone(),
                state.config.local_port,
            )
        })
        .await;
    assert_eq!(source, Some(SubscriptionSource::Url { url }));
    assert_eq!(port, original_port);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cache_cold_start_and_invalidation_cost_the_expected_fetches() {
    let (url, hits) = spawn_subscription_server().await;
    let (_dir, handle) = spawn_service().await;
    let hits_now = || hits.load(Ordering::SeqCst);
    install_url(&handle, &url).await;
    assert_eq!(hits_now(), 1);
    let cache_file = handle
        .with_state(|state| cache::cache_path(&state.state_dir))
        .await;

    // Cold start: file present, memory empty -> no fetch.
    handle
        .with_state(|state| state.subscription_cache = None)
        .await;
    assert!(!matches!(
        preview(&handle).await.last(),
        Some(IpcResponse::Error { .. })
    ));
    assert_eq!(hits_now(), 1, "cold start reads the cache file");

    // Fingerprint mismatch -> one fetch (and the cache is rewritten).
    let mut value: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&cache_file).unwrap()).unwrap();
    value["source_fingerprint"] = "0000000000000000".into();
    std::fs::write(&cache_file, serde_json::to_vec(&value).unwrap()).unwrap();
    handle
        .with_state(|state| state.subscription_cache = None)
        .await;
    let _ = preview(&handle).await;
    assert_eq!(hits_now(), 2, "fingerprint mismatch refetches once");
    let _ = preview(&handle).await;
    assert_eq!(hits_now(), 2);

    // Corrupt cache file -> one fetch.
    std::fs::write(&cache_file, b"{ not json").unwrap();
    handle
        .with_state(|state| state.subscription_cache = None)
        .await;
    let _ = preview(&handle).await;
    assert_eq!(hits_now(), 3, "corrupt cache refetches once");

    // Delete, then install again -> exactly one fetch.
    expect_ok(
        "DeleteSubscription",
        &call(&handle, IpcCommand::DeleteSubscription).await,
    );
    assert!(!cache_file.exists());
    install_url(&handle, &url).await;
    assert_eq!(hits_now(), 4, "re-install fetches once");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn empty_subscription_is_cached_and_fails_fast() {
    let (url, hits) = spawn_server_with_body("# nothing usable\n").await;
    let (_dir, handle) = spawn_service().await;
    let source_url = url.clone();
    handle
        .with_state(move |state| {
            state.config.subscription_source = Some(SubscriptionSource::Url { url: source_url });
        })
        .await;
    for round in 0..3 {
        let responses = call(&handle, IpcCommand::SelectProfile { tag: "x".into() }).await;
        match responses.last() {
            Some(IpcResponse::Error { error, .. }) => {
                assert_eq!(error.code, "subscription.no_profiles", "round {round}")
            }
            other => panic!("round {round}: expected no_profiles, got {other:?}"),
        }
    }
    assert_eq!(hits.load(Ordering::SeqCst), 1, "empty result is cached");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_cache_persist_drops_the_in_memory_copy() {
    let (_dir, handle) = spawn_service().await;
    let kept = handle
        .with_state(|state| {
            let path = cache::cache_path(&state.state_dir);
            // A non-empty directory at the target makes the final rename fail.
            std::fs::create_dir_all(path.join("blocker")).unwrap();
            let source = SubscriptionSource::Inline {
                body: SAMPLE_VLESS.into(),
            };
            cache::store(state, &source, vec![SAMPLE_VLESS.into()], None);
            state.subscription_cache.is_some()
        })
        .await;
    assert!(!kept, "memory must not outlive a failed disk write");
}
