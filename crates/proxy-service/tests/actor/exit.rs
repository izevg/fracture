use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proxy_core::{AppConfig, IpcCommand, IpcResponse, SubscriptionSource};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::ipc::handler::handle_command;
use proxy_service::runtime::supervisor::SupervisorConfig;
use proxy_service::state::InnerState;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpListener;

struct RecordingAdapter {
    calls: Arc<Mutex<Vec<String>>>,
}

type CallLog = Arc<Mutex<Vec<String>>>;

impl RecordingAdapter {
    fn new() -> (Self, CallLog) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        (
            Self {
                calls: Arc::clone(&calls),
            },
            calls,
        )
    }
}

impl SystemProxyAdapter for RecordingAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        self.calls.lock().expect("calls").push("enable".into());
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.calls.lock().expect("calls").push("disable".into());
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
        Ok(())
    }

    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.calls.lock().expect("calls").push("restore".into());
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        self.calls
            .lock()
            .expect("calls")
            .push("disable_owned".into());
        Ok(())
    }
}

const SAMPLE_VLESS: &str =
    "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

fn mock_xray() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
}

fn exiting_xray() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/support/fixtures/exiting-xray.sh")
}

async fn spawn_with(
    adapter: RecordingAdapter,
    xray: std::path::PathBuf,
    local_port: u16,
) -> (tempfile::TempDir, ServiceHandle) {
    spawn_with_supervisor(adapter, xray, local_port, SupervisorConfig::test_fast()).await
}

async fn spawn_with_supervisor(
    adapter: RecordingAdapter,
    xray: std::path::PathBuf,
    local_port: u16,
    supervisor: SupervisorConfig,
) -> (tempfile::TempDir, ServiceHandle) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if xray.is_file() {
            let _ = std::fs::set_permissions(&xray, std::fs::Permissions::from_mode(0o755));
        }
    }
    // No process-global env: tests in this binary run in parallel threads, so
    // FRACTURE_XRAY / FRACTURE_STATE_DIR set_var raced and one test's InnerState
    // resolved another test's xray binary (mock-xray instead of exiting-xray).
    let dir = tempfile::tempdir().expect("tempdir");
    let xray_config_path = dir.path().join("xray-config.json");
    let config = AppConfig {
        local_port,
        xray_config_path: Some(xray_config_path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    let engine = crate::support::engine(xray, &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.path().join("config.toml"),
        engine,
        dir.path().join("state"),
    );
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    inner.set_adapter(Arc::new(adapter));
    let handle = actor::spawn_with_supervisor(inner, supervisor).await;
    (dir, handle)
}

async fn call(handle: &ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
    handle_command(handle.clone(), command, &PeerIdentity::privileged_test()).await
}

async fn serve_subscription_after(delay: Duration, body: String) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind sub server");
    let port = listener.local_addr().expect("addr").port();
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            tokio::time::sleep(delay).await;
            let header = format!(
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(header.as_bytes()).await;
            let _ = stream.write_all(body.as_bytes()).await;
        }
    });
    port
}

fn restored_or_disabled(calls: &[String]) -> bool {
    calls
        .iter()
        .any(|call| call == "disable_owned" || call == "restore")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn child_exit_during_slow_update_is_restarted() {
    let listener = crate::support::reserve_inbound().await;
    let port = listener.local_addr().expect("addr").port();
    let (adapter, _calls) = RecordingAdapter::new();
    let (_dir, handle) = spawn_with(adapter, mock_xray(), port).await;

    let enable = call(&handle, IpcCommand::EnableProxy).await;
    assert!(
        matches!(enable.last(), Some(IpcResponse::Ok)),
        "enable: {enable:?}"
    );

    let install = call(
        &handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Inline {
                body: SAMPLE_VLESS.into(),
            },
        },
    )
    .await;
    assert!(
        matches!(install.last(), Some(IpcResponse::Subscription { .. })),
        "install: {install:?}"
    );

    let sub_port = serve_subscription_after(Duration::from_secs(1), SAMPLE_VLESS.into()).await;
    handle
        .with_state(move |state| {
            state.config.subscription_source = Some(SubscriptionSource::Url {
                url: format!("http://127.0.0.1:{sub_port}/sub"),
            });
        })
        .await;

    let pid = handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .expect("child pid");

    let update = tokio::spawn({
        let handle = handle.clone();
        async move { call(&handle, IpcCommand::UpdateSubscription).await }
    });

    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();

    let update_result = tokio::time::timeout(Duration::from_secs(5), update)
        .await
        .expect("update join timeout")
        .expect("update join");
    assert!(
        matches!(
            update_result.last(),
            Some(IpcResponse::Subscription { .. }) | Some(IpcResponse::Error { .. })
        ),
        "update: {update_result:?}"
    );

    let started = Instant::now();
    let new_pid = loop {
        let current = handle
            .with_state(|state| state.xray_engine.child_pid())
            .await;
        if current.is_some_and(|next| next != pid) {
            break current;
        }
        let snapshot = handle.status();
        if started.elapsed() > Duration::from_secs(2) {
            panic!(
                "exit during busy update did not restart a new child (old pid={pid}); status={snapshot:?}"
            );
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    assert!(
        new_pid.is_some_and(|next| next != pid),
        "supervisor must start a new xray after exit during UpdateSubscription"
    );

    drop(listener);
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn idle_actor_does_not_spin_after_stop() {
    let (adapter, _calls) = RecordingAdapter::new();
    let (_dir, handle) = spawn_with(adapter, mock_xray(), crate::support::free_port().await).await;
    let _ = call(&handle, IpcCommand::DisableProxy).await;

    // GetConfig is actor-routed (GetStatus is served from the watch and proves nothing).
    let config = call(&handle, IpcCommand::GetConfig).await;
    assert!(
        matches!(config[0], IpcResponse::Config { .. }),
        "{config:?}"
    );

    let before = handle.wakeups();
    tokio::time::sleep(Duration::from_millis(400)).await;
    let idle_wakeups = handle.wakeups() - before;
    assert!(
        idle_wakeups <= 2,
        "idle actor woke {idle_wakeups} times in 400ms — busy-loop"
    );

    let before = handle.wakeups();
    for _ in 0..5 {
        let config = call(&handle, IpcCommand::GetConfig).await;
        assert!(matches!(config[0], IpcResponse::Config { .. }));
    }
    assert_eq!(handle.wakeups() - before, 5, "one wakeup per command");
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_during_slow_fetch_restores_within_3s() {
    let inbound = crate::support::reserve_inbound().await;
    let inbound_port = inbound.local_addr().expect("addr").port();
    let (adapter, calls) = RecordingAdapter::new();
    let (_dir, handle) = spawn_with(adapter, mock_xray(), inbound_port).await;

    let enable = call(&handle, IpcCommand::EnableProxy).await;
    assert!(matches!(enable.last(), Some(IpcResponse::Ok)), "{enable:?}");
    let _ = call(
        &handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Inline {
                body: SAMPLE_VLESS.into(),
            },
        },
    )
    .await;

    let hang = TcpListener::bind("127.0.0.1:0").await.expect("hang bind");
    let hang_port = hang.local_addr().expect("addr").port();
    handle
        .with_state(move |state| {
            state.config.subscription_source = Some(SubscriptionSource::Url {
                url: format!("http://127.0.0.1:{hang_port}/hang"),
            });
        })
        .await;

    let update = tokio::spawn({
        let handle = handle.clone();
        async move { call(&handle, IpcCommand::UpdateSubscription).await }
    });
    tokio::time::sleep(Duration::from_millis(80)).await;

    let started = Instant::now();
    handle.shutdown().await;
    let elapsed = started.elapsed();
    assert!(
        elapsed < Duration::from_secs(3),
        "shutdown during fetch took {elapsed:?}"
    );

    let recorded = calls.lock().expect("calls").clone();
    assert!(
        restored_or_disabled(&recorded),
        "shutdown must restore/disable OS proxy, got {recorded:?}"
    );

    let _ = tokio::time::timeout(Duration::from_secs(1), update).await;
    drop(hang);
    drop(inbound);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn give_up_without_enable_makes_no_os_calls() {
    let (adapter, calls) = RecordingAdapter::new();
    let (_dir, handle) =
        spawn_with(adapter, exiting_xray(), crate::support::free_port().await).await;
    // Regression: the fixture binary must be the one the engine runs, not a
    // sibling test's mock leaked through process-global env.
    assert!(
        handle
            .status()
            .engine
            .xray_bin
            .as_deref()
            .is_some_and(|bin| bin.ends_with("exiting-xray.sh")),
        "engine must use the injected exiting-xray, got {:?}",
        handle.status().engine.xray_bin
    );

    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        call(&handle, IpcCommand::EnableProxy),
    )
    .await;

    let started = Instant::now();
    loop {
        let snapshot = handle.status();
        let last = snapshot
            .service
            .last_error
            .clone()
            .or(snapshot.engine.last_error.clone());
        if last.as_deref().is_some_and(|msg| {
            snapshot.service.state == proxy_core::ServiceState::Error
                || msg.contains("exited repeatedly")
        }) {
            break;
        }
        if started.elapsed() > Duration::from_secs(3) {
            panic!("did not give up; status={snapshot:?}");
        }
        tokio::time::sleep(Duration::from_millis(30)).await;
    }

    let snapshot = handle.status();
    assert_eq!(snapshot.service.state, proxy_core::ServiceState::Error);
    assert!(
        snapshot
            .service
            .last_error
            .as_deref()
            .is_some_and(|msg| msg.contains("exited repeatedly")),
        "expected engine.exited message, got {:?}",
        snapshot.service.last_error
    );

    // Nothing was ever enabled, so give-up must not touch the OS proxy at all.
    let recorded = calls.lock().expect("calls").clone();
    assert!(
        recorded.is_empty(),
        "give-up without a prior enable must make no OS calls, got {recorded:?}"
    );
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn delete_active_subscription_clears_restart() {
    let listener = crate::support::reserve_inbound().await;
    let port = listener.local_addr().expect("addr").port();
    let (adapter, _calls) = RecordingAdapter::new();
    let supervisor = SupervisorConfig {
        backoff: [Duration::from_millis(400); 5],
        ..SupervisorConfig::test_fast()
    };
    let (_dir, handle) = spawn_with_supervisor(adapter, mock_xray(), port, supervisor).await;

    let enable = call(&handle, IpcCommand::EnableProxy).await;
    assert!(matches!(enable.last(), Some(IpcResponse::Ok)), "{enable:?}");
    let _ = call(
        &handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Inline {
                body: SAMPLE_VLESS.into(),
            },
        },
    )
    .await;

    // Kill xray so the supervisor has a pending restart (`restart_at`) to clear.
    let pid = handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .expect("child pid");
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();
    let started = Instant::now();
    while handle
        .with_state(|state| state.xray_engine.has_child_watch())
        .await
    {
        assert!(started.elapsed() < Duration::from_secs(2), "exit not seen");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let delete = call(&handle, IpcCommand::DeleteSubscription).await;
    assert!(matches!(delete[0], IpcResponse::Ok), "{delete:?}");

    tokio::time::sleep(Duration::from_millis(900)).await;
    let running = handle
        .with_state(|state| state.xray_engine.is_running() || state.xray_engine.has_child_watch())
        .await;
    assert!(!running, "delete must not leave a scheduled/running child");
    assert!(!handle.status().engine.running);

    drop(listener);
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restart_engine_while_disconnected_does_not_stay_starting() {
    let (adapter, _calls) = RecordingAdapter::new();
    let (_dir, handle) = spawn_with(adapter, mock_xray(), crate::support::free_port().await).await;

    // A config must exist so RestartEngine reaches the disconnected branch.
    let install = call(
        &handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Inline {
                body: SAMPLE_VLESS.into(),
            },
        },
    )
    .await;
    assert!(
        matches!(install.last(), Some(IpcResponse::Subscription { .. })),
        "{install:?}"
    );

    let restart = call(&handle, IpcCommand::RestartEngine).await;
    assert!(
        matches!(restart.last(), Some(IpcResponse::Ok)),
        "{restart:?}"
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(
        !handle.status().engine.running,
        "RestartEngine while disconnected must not leave engine.running/Starting"
    );
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn give_up_fails_parked_enable_and_keeps_error() {
    let (adapter, calls) = RecordingAdapter::new();
    let (_dir, handle) =
        spawn_with(adapter, exiting_xray(), crate::support::free_port().await).await;

    let enable = tokio::time::timeout(
        Duration::from_secs(4),
        call(&handle, IpcCommand::EnableProxy),
    )
    .await
    .expect("give-up must answer the parked Enable before the listen budget");
    match enable.last() {
        Some(IpcResponse::Error { error, .. }) => assert_eq!(error.code, "engine.exited"),
        other => panic!("expected engine.exited, got {other:?}"),
    }

    // Outlive the listen budget: the poll must not overwrite the error.
    tokio::time::sleep(Duration::from_millis(5600)).await;
    let snapshot = handle.status();
    assert!(
        snapshot
            .service
            .last_error
            .as_deref()
            .is_some_and(|msg| msg.contains("exited repeatedly")),
        "last_error changed after give-up: {:?}",
        snapshot.service.last_error
    );
    let recorded = calls.lock().expect("calls").clone();
    assert!(
        recorded.is_empty(),
        "give-up without a prior enable must make no OS calls: {recorded:?}"
    );
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn listen_timeout_restarts_child_and_fails_enable_only_on_give_up() {
    // Nothing listens on this port, so a live mock xray never becomes ready.
    let port = crate::support::free_port().await;
    let (adapter, calls) = RecordingAdapter::new();
    let supervisor = SupervisorConfig {
        max_restarts: 1,
        ..SupervisorConfig::test_fast()
    };
    let (_dir, handle) = spawn_with_supervisor(adapter, mock_xray(), port, supervisor).await;

    let mut enable = tokio::spawn({
        let handle = handle.clone();
        async move { call(&handle, IpcCommand::EnableProxy).await }
    });
    tokio::time::sleep(Duration::from_millis(600)).await;
    let first_pid = handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .expect("child running during listen wait");

    // Past the first listen budget: the child was killed and restarted, and the
    // parked Enable must still be waiting (restart is not give-up).
    tokio::time::sleep(Duration::from_millis(5600)).await;
    assert!(!enable.is_finished(), "Enable failed before give-up");
    let alive = std::process::Command::new("kill")
        .args(["-0", &first_pid.to_string()])
        .status()
        .map(|status| status.success())
        .unwrap_or(false);
    let current = handle
        .with_state(|state| state.xray_engine.child_pid())
        .await;
    assert!(!alive, "timed-out child must be killed");
    assert_ne!(
        current,
        Some(first_pid),
        "supervisor must restart a fresh child"
    );

    let responses = tokio::time::timeout(Duration::from_secs(8), &mut enable)
        .await
        .expect("enable must fail on give-up")
        .expect("enable join");
    match responses.last() {
        Some(IpcResponse::Error { error, .. }) => assert_eq!(error.code, "engine.not_listening"),
        other => panic!("expected engine.not_listening, got {other:?}"),
    }
    let recorded = calls.lock().expect("calls").clone();
    assert!(
        recorded.is_empty(),
        "OS proxy must never be touched for a child that never listened: {recorded:?}"
    );
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn config_driven_restart_goes_through_supervisor() {
    let listener = crate::support::reserve_inbound().await;
    let port = listener.local_addr().expect("addr").port();
    let (adapter, _calls) = RecordingAdapter::new();
    let (_dir, handle) = spawn_with(adapter, mock_xray(), port).await;
    let enable = call(&handle, IpcCommand::EnableProxy).await;
    assert!(matches!(enable.last(), Some(IpcResponse::Ok)), "{enable:?}");
    let before = handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .expect("pid");

    let install = call(
        &handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Inline {
                body: SAMPLE_VLESS.into(),
            },
        },
    )
    .await;
    assert!(
        matches!(install.last(), Some(IpcResponse::Subscription { .. })),
        "{install:?}"
    );

    let (after, pending) = handle
        .with_state(|state| {
            (
                state.xray_engine.child_pid(),
                state.engine_restart_requested,
            )
        })
        .await;
    assert!(!pending, "restart request must be consumed by the actor");
    assert!(
        after.is_some_and(|pid| pid != before),
        "child must be restarted"
    );

    drop(listener);
    handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_inbound_while_connected_restores_os_proxy() {
    let inbound = crate::support::reserve_inbound().await;
    let port = inbound.local_addr().expect("addr").port();
    let (adapter, calls) = RecordingAdapter::new();
    let (_dir, handle) = spawn_with(adapter, mock_xray(), port).await;

    let enable = call(&handle, IpcCommand::EnableProxy).await;
    assert!(matches!(enable.last(), Some(IpcResponse::Ok)), "{enable:?}");
    assert!(calls.lock().expect("calls").iter().any(|c| c == "enable"));

    // The engine process stays alive but its inbound disappears.
    drop(inbound);

    let started = Instant::now();
    loop {
        if restored_or_disabled(&calls.lock().expect("calls")) && !handle.status().proxy.enabled {
            break;
        }
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "OS proxy restore was not reflected in status; calls={:?}, status={:?}",
            calls.lock().expect("calls"),
            handle.status()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    handle.shutdown().await;
}
