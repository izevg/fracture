use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proxy_core::{AppConfig, BypassEntry, IpcCommand, IpcResponse, RuleKind, WhitelistEntry};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::ipc::handler::handle_command;
use proxy_service::runtime::supervisor::SupervisorConfig;
use proxy_service::state::InnerState;
use uuid::Uuid;

struct RecordingAdapter {
    calls: Arc<Mutex<Vec<String>>>,
    enable_delay: Duration,
    enabled: Arc<Mutex<bool>>,
}

type CallLog = Arc<Mutex<Vec<String>>>;
type EnabledFlag = Arc<Mutex<bool>>;

impl RecordingAdapter {
    fn new(enable_delay: Duration) -> (Self, CallLog, EnabledFlag) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let enabled = Arc::new(Mutex::new(false));
        (
            Self {
                calls: Arc::clone(&calls),
                enable_delay,
                enabled: Arc::clone(&enabled),
            },
            calls,
            enabled,
        )
    }
}

impl SystemProxyAdapter for RecordingAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        if !self.enable_delay.is_zero() {
            std::thread::sleep(self.enable_delay);
        }
        self.calls.lock().expect("calls").push("enable".into());
        *self.enabled.lock().expect("enabled") = true;
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.calls.lock().expect("calls").push("disable".into());
        *self.enabled.lock().expect("enabled") = false;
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
        self.calls.lock().expect("calls").push("restore".into());
        *self.enabled.lock().expect("enabled") = false;
        Ok(())
    }

    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.calls.lock().expect("calls").push("restore".into());
        *self.enabled.lock().expect("enabled") = false;
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        self.calls
            .lock()
            .expect("calls")
            .push("disable_owned".into());
        *self.enabled.lock().expect("enabled") = false;
        Ok(())
    }
}

fn mock_xray() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
}

async fn spawn_with_adapter(
    adapter: RecordingAdapter,
    local_port: u16,
) -> (tempfile::TempDir, ServiceHandle) {
    // No process env: tests run in parallel threads; inject xray and state dir per InnerState.
    let dir = tempfile::tempdir().expect("tempdir");
    let config = AppConfig {
        local_port,
        xray_config_path: Some(
            dir.path()
                .join("xray-config.json")
                .to_string_lossy()
                .into_owned(),
        ),
        ..Default::default()
    };
    let engine = crate::support::engine(mock_xray(), &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.path().join("config.toml"),
        engine,
        dir.path().join("state"),
    );
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    inner.set_adapter(Arc::new(adapter));
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    (dir, handle)
}

async fn call(handle: &ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
    handle_command(handle.clone(), command, &PeerIdentity::privileged_test()).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn get_status_stays_fast_while_enable_blocks_on_adapter() {
    let listener = crate::support::reserve_inbound().await;
    let port = listener.local_addr().expect("addr").port();
    let (adapter, _calls, _enabled) = RecordingAdapter::new(Duration::from_secs(2));
    let (_dir, handle) = spawn_with_adapter(adapter, port).await;

    let enable = tokio::spawn({
        let handle = handle.clone();
        async move { call(&handle, IpcCommand::EnableProxy).await }
    });

    tokio::time::sleep(Duration::from_millis(150)).await;
    let started = Instant::now();
    let status = call(&handle, IpcCommand::GetStatus).await;
    let elapsed = started.elapsed();
    tracing::info!(?elapsed, "GetStatus while enable in progress");
    eprintln!("GetStatus while enable in progress: {elapsed:?}");
    assert!(
        elapsed < Duration::from_millis(50),
        "GetStatus took {elapsed:?}, expected < 50ms"
    );
    assert!(matches!(status[0], IpcResponse::Status { .. }));

    let _ = tokio::time::timeout(Duration::from_secs(5), enable).await;
    drop(listener);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disable_during_enable_poll_wins() {
    let listener = crate::support::reserve_inbound().await;
    let port = listener.local_addr().expect("addr").port();
    let (adapter, calls, enabled) = RecordingAdapter::new(Duration::from_millis(400));
    let (_dir, handle) = spawn_with_adapter(adapter, port).await;

    let enable = tokio::spawn({
        let handle = handle.clone();
        async move { call(&handle, IpcCommand::EnableProxy).await }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;
    let disable = call(&handle, IpcCommand::DisableProxy).await;
    assert!(matches!(disable[0], IpcResponse::Ok));

    let enable_result = enable.await.expect("join");
    match &enable_result[0] {
        IpcResponse::Error { error, .. } => {
            assert_eq!(error.code, "engine.cancelled");
        }
        IpcResponse::Ok => {}
        other => panic!("unexpected enable result {other:?}"),
    }

    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !*enabled.lock().expect("enabled"),
        "proxy must not stay enabled after Disable during enable"
    );
    let recorded = calls.lock().expect("calls").clone();
    assert!(
        recorded.last() != Some(&"enable".to_string()) || recorded.contains(&"disable".to_string()),
        "unexpected adapter calls: {recorded:?}"
    );
    drop(listener);
}

#[tokio::test]
async fn concurrent_save_config_is_serialized() {
    let (adapter, _calls, _enabled) = RecordingAdapter::new(Duration::ZERO);
    let (_dir, handle) = spawn_with_adapter(adapter, 23456).await;
    let peer = PeerIdentity::privileged_test();

    let a = AppConfig {
        whitelist: vec![WhitelistEntry {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: "aaa.example".into(),
            kind: RuleKind::Domain,
        }],
        ..Default::default()
    };
    let b = AppConfig {
        whitelist: vec![WhitelistEntry {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: "bbb.example".into(),
            kind: RuleKind::Domain,
        }],
        bypass: vec![BypassEntry {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: "localhost".into(),
            kind: RuleKind::Domain,
        }],
        ..Default::default()
    };

    let (ra, rb) = tokio::join!(
        handle.call(IpcCommand::SaveConfig { config: a }, peer.clone()),
        handle.call(IpcCommand::SaveConfig { config: b }, peer),
    );
    assert!(matches!(ra.last(), Some(IpcResponse::Ok)));
    assert!(matches!(rb.last(), Some(IpcResponse::Ok)));

    let tags = handle
        .with_state(|state| {
            state
                .config
                .whitelist
                .iter()
                .map(|entry| entry.value.clone())
                .collect::<Vec<_>>()
        })
        .await;
    assert!(
        tags == ["aaa.example"] || tags == ["bbb.example"],
        "final whitelist should be one complete save, got {tags:?}"
    );
}

#[tokio::test]
async fn shutdown_without_enable_makes_no_os_calls() {
    let (adapter, calls, _enabled) = RecordingAdapter::new(Duration::ZERO);
    let (_dir, handle) = spawn_with_adapter(adapter, 23457).await;
    handle.shutdown().await;
    let recorded = calls.lock().expect("calls").clone();
    assert!(
        recorded.is_empty(),
        "never-enabled service must not touch the OS proxy on shutdown, got {recorded:?}"
    );
}

fn valid_snapshot_json() -> String {
    serde_json::to_string(&ProxySnapshot {
        http: ProxyEndpointSnapshot::disabled(),
        https: ProxyEndpointSnapshot::disabled(),
        socks: ProxyEndpointSnapshot::disabled(),
        bypass: Vec::new(),
        managed_services: None,
        wininet: None,
        winhttp: None,
    })
    .expect("snapshot json")
}

async fn spawn_on_state_dir(
    dir: &std::path::Path,
    state_dir: &std::path::Path,
    adapter: RecordingAdapter,
) -> ServiceHandle {
    let config = AppConfig {
        xray_config_path: Some(dir.join("xray-config.json").to_string_lossy().into_owned()),
        ..Default::default()
    };
    let engine = crate::support::engine(mock_xray(), &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.join("config.toml"),
        engine,
        state_dir.to_path_buf(),
    );
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    inner.set_adapter(Arc::new(adapter));
    actor::spawn(inner).await
}

#[tokio::test]
async fn startup_reconcile_restores_once_and_forgets_snapshot() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().join("state");
    std::fs::create_dir_all(&state_dir).expect("state dir");
    let snapshot_path = state_dir.join("proxy-snapshot.json");
    std::fs::write(&snapshot_path, valid_snapshot_json()).expect("snapshot");

    let (adapter, calls, _enabled) = RecordingAdapter::new(Duration::ZERO);
    let handle = spawn_on_state_dir(dir.path(), &state_dir, adapter).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        calls.lock().expect("calls").clone(),
        vec!["restore".to_string()],
        "first startup restores the valid snapshot"
    );
    assert!(
        !snapshot_path.exists(),
        "restore must forget the snapshot file"
    );
    handle.shutdown().await;

    // Second startup on the same state dir must not re-apply anything.
    let (adapter, calls, _enabled) = RecordingAdapter::new(Duration::ZERO);
    let handle = spawn_on_state_dir(dir.path(), &state_dir, adapter).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        calls.lock().expect("calls").is_empty(),
        "stale snapshot reapplied on second startup: {:?}",
        calls.lock().expect("calls")
    );
    handle.shutdown().await;
}

#[tokio::test]
async fn startup_reconcile_drops_unreadable_snapshot_without_os_calls() {
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().join("state");
    std::fs::create_dir_all(&state_dir).expect("state dir");
    std::fs::write(state_dir.join("proxy-snapshot.json"), "{}").expect("snapshot");

    let (adapter, calls, _enabled) = RecordingAdapter::new(Duration::ZERO);
    let handle = spawn_on_state_dir(dir.path(), &state_dir, adapter).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let recorded = calls.lock().expect("calls").clone();
    assert!(
        recorded.is_empty(),
        "unreadable snapshot must not trigger blind OS changes, got {recorded:?}"
    );
    assert!(!state_dir.join("proxy-snapshot.json").exists());
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_timeout_aborts_actor_task() {
    let listener = crate::support::reserve_inbound().await;
    let port = listener.local_addr().expect("addr").port();
    // Adapter enable outlives SHUTDOWN_BUDGET, wedging the actor mid-command.
    let (adapter, _calls, _enabled) = RecordingAdapter::new(Duration::from_secs(8));
    let (_dir, handle) = spawn_with_adapter(adapter, port).await;
    let done = handle.shutdown_done_flag();

    let enable = tokio::spawn({
        let handle = handle.clone();
        async move { call(&handle, IpcCommand::EnableProxy).await }
    });
    tokio::time::sleep(Duration::from_millis(600)).await;

    let started = Instant::now();
    handle.shutdown().await;
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(2900) && elapsed < Duration::from_secs(4),
        "shutdown must give up after the 3s budget, took {elapsed:?}"
    );
    assert!(
        !done.load(std::sync::atomic::Ordering::SeqCst),
        "actor never acknowledged; the exit guard must restore"
    );
    let reply = tokio::time::timeout(Duration::from_secs(1), enable)
        .await
        .expect("aborted actor must drop the parked reply")
        .expect("join");
    assert!(
        matches!(reply.last(), Some(IpcResponse::Error { .. })),
        "{reply:?}"
    );
    drop(listener);
}
