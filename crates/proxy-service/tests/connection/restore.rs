//! FIX3-BE02: Fracture restores only what it changed; OS mutations are serialized
//! through one gate; a failed post-command restart is visible to the UI.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proxy_core::{
    AppConfig, IpcCommand, IpcResponse, SubscriptionProgressPhase, SubscriptionSource,
};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::ProxySnapshot;
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::ops::connection::{self, EnableError};
use proxy_service::runtime::supervisor::SupervisorConfig;
use proxy_service::state::{AdapterHolder, InnerState};
use proxy_service::strategy::{ConnectionStrategy, Reconciled, StrategyEnv, SystemProxy};
use tokio::net::TcpListener;

#[derive(Clone, Copy, PartialEq)]
enum RestoreMode {
    Ok,
    ForgetFails,
    RestoreFails,
}

struct ModelAdapter {
    calls: Arc<Mutex<Vec<String>>>,
    enabled: Arc<AtomicBool>,
    /// Persisted like the real adapters do: written on enable, removed on forget.
    snapshot_path: Option<std::path::PathBuf>,
    restore_mode: RestoreMode,
    owned_fails: bool,
    enable_delay: Duration,
}

struct Probe {
    calls: Arc<Mutex<Vec<String>>>,
    enabled: Arc<AtomicBool>,
}

impl Probe {
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl ModelAdapter {
    fn new(snapshot_path: Option<std::path::PathBuf>, restore_mode: RestoreMode) -> (Self, Probe) {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let enabled = Arc::new(AtomicBool::new(false));
        (
            Self {
                calls: Arc::clone(&calls),
                enabled: Arc::clone(&enabled),
                snapshot_path,
                restore_mode,
                owned_fails: false,
                enable_delay: Duration::ZERO,
            },
            Probe { calls, enabled },
        )
    }

    fn log(&self, entry: impl Into<String>) {
        self.calls.lock().unwrap().push(entry.into());
    }
}

impl SystemProxyAdapter for ModelAdapter {
    fn enable(&self, host: &str, port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        self.log(format!("enable_start:{host}:{port}"));
        if let Some(path) = &self.snapshot_path {
            std::fs::write(path, serde_json::to_vec(&ProxySnapshot::empty()).unwrap()).unwrap();
        }
        std::thread::sleep(self.enable_delay);
        self.enabled.store(true, Ordering::SeqCst);
        self.log("enable_end");
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        self.log("disable");
        self.enabled.store(false, Ordering::SeqCst);
        Ok(())
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        Ok(ProxyStatusReport::disabled(&[]))
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        Ok(ProxySnapshot::empty())
    }

    fn restore(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.log("restore_keep");
        Ok(())
    }

    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        match self.restore_mode {
            RestoreMode::RestoreFails => {
                self.log("restore_failed");
                Err(OsProxyError::RestoreFailed("simulated".into()))
            }
            mode => {
                self.log("restore");
                self.enabled.store(false, Ordering::SeqCst);
                if mode == RestoreMode::ForgetFails {
                    return Err(OsProxyError::SnapshotForgetFailed("simulated".into()));
                }
                if let Some(path) = &self.snapshot_path {
                    let _ = std::fs::remove_file(path);
                }
                Ok(())
            }
        }
    }

    fn disable_owned(&self, host: &str, port: u16) -> Result<(), OsProxyError> {
        self.log(format!("disable_owned:{host}:{port}"));
        if self.owned_fails {
            return Err(OsProxyError::OperationFailed("simulated".into()));
        }
        self.enabled.store(false, Ordering::SeqCst);
        Ok(())
    }

    /// The OS "orphan" is modelled by the `enabled` flag being set with no snapshot.
    fn clear_loopback_orphan(&self, host: &str, port: u16) -> Result<bool, OsProxyError> {
        self.log(format!("clear_orphan:{host}:{port}"));
        Ok(self.enabled.swap(false, Ordering::SeqCst))
    }
}

fn mock_xray() -> std::path::PathBuf {
    std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh")
}

const SAMPLE_VLESS: &str =
    "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

struct Harness {
    _dir: tempfile::TempDir,
    handle: ServiceHandle,
    snapshot_path: std::path::PathBuf,
    _inbound: TcpListener,
    port: u16,
}

async fn harness(
    xray: std::path::PathBuf,
    restore_mode: RestoreMode,
    persist_snapshot: bool,
    owned_fails: bool,
) -> (Harness, Probe) {
    // No process env: tests run in parallel threads; inject xray and state dir per InnerState.
    let dir = tempfile::tempdir().expect("tempdir");
    let inbound = crate::support::reserve_inbound().await;
    let port = inbound.local_addr().unwrap().port();
    let config = AppConfig {
        local_port: port,
        xray_config_path: Some(
            dir.path()
                .join("xray-config.json")
                .to_string_lossy()
                .into_owned(),
        ),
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
    let snapshot_path = inner.proxy_snapshot_path();
    std::fs::create_dir_all(snapshot_path.parent().unwrap()).unwrap();
    let (mut adapter, probe) = ModelAdapter::new(
        persist_snapshot.then(|| snapshot_path.clone()),
        restore_mode,
    );
    adapter.owned_fails = owned_fails;
    inner.set_adapter(Arc::new(adapter));
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    (
        Harness {
            _dir: dir,
            handle,
            snapshot_path,
            _inbound: inbound,
            port,
        },
        probe,
    )
}

async fn call(handle: &ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
    handle.call(command, PeerIdentity::privileged_test()).await
}

async fn enable(h: &Harness) {
    let responses = call(&h.handle, IpcCommand::EnableProxy).await;
    assert!(
        matches!(responses.last(), Some(IpcResponse::Ok)),
        "{responses:?}"
    );
}

/// Exact-entry count: `"disable"` never matches `"disable_owned:..."`.
fn calls_exact(probe: &Probe, entry: &str) -> usize {
    probe.calls().iter().filter(|call| *call == entry).count()
}

fn calls_with(probe: &Probe, prefix: &str) -> usize {
    probe
        .calls()
        .iter()
        .filter(|call| call.starts_with(prefix))
        .count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_disconnect_shutdown_never_disables_blindly() {
    let (h, probe) = harness(mock_xray(), RestoreMode::Ok, true, false).await;
    enable(&h).await;
    let off = call(&h.handle, IpcCommand::DisableProxy).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");
    h.handle.shutdown().await;

    let calls = probe.calls();
    assert_eq!(
        calls_exact(&probe, "disable"),
        0,
        "blind disable: {calls:?}"
    );
    assert_eq!(calls_with(&probe, "disable_owned"), 0, "{calls:?}");
    assert_eq!(calls_with(&probe, "restore"), 1, "{calls:?}");
    assert!(!h.snapshot_path.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lost_snapshot_disables_only_owned_endpoint() {
    let (h, probe) = harness(mock_xray(), RestoreMode::Ok, false, false).await;
    enable(&h).await;
    h.handle.shutdown().await;

    let owned = format!("disable_owned:127.0.0.1:{}", h.port);
    assert_eq!(calls_with(&probe, &owned), 1, "{:?}", probe.calls());
    assert_eq!(calls_exact(&probe, "disable"), 0);
    assert!(!probe.enabled.load(Ordering::SeqCst));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restore_ok_but_forget_failed_is_still_restored() {
    let (h, probe) = harness(mock_xray(), RestoreMode::ForgetFails, true, false).await;
    enable(&h).await;
    let off = call(&h.handle, IpcCommand::DisableProxy).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");

    let calls = probe.calls();
    assert_eq!(calls_with(&probe, "restore"), 1, "{calls:?}");
    assert_eq!(
        calls_with(&probe, "disable"),
        0,
        "disable after restore: {calls:?}"
    );
    assert_eq!(calls_exact(&probe, "restore"), 1, "{calls:?}");
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_restore_keeps_snapshot_and_falls_back_to_owned_only() {
    let (h, probe) = harness(mock_xray(), RestoreMode::RestoreFails, true, false).await;
    enable(&h).await;
    assert!(h.snapshot_path.exists());
    let off = call(&h.handle, IpcCommand::DisableProxy).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");

    assert!(h.snapshot_path.exists(), "snapshot must survive for retry");
    let owned = format!("disable_owned:127.0.0.1:{}", h.port);
    assert_eq!(calls_with(&probe, &owned), 1, "{:?}", probe.calls());
    assert_eq!(calls_exact(&probe, "disable"), 0);
    h.handle.shutdown().await;
}

#[cfg(unix)]
#[test]
fn restore_with_undeletable_snapshot_file_never_disables() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let state = dir.path().join("state");
    std::fs::create_dir_all(&state).unwrap();
    let path = state.join("proxy-snapshot.json");
    std::fs::write(&path, serde_json::to_vec(&ProxySnapshot::empty()).unwrap()).unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).unwrap();

    let (adapter, probe) = ModelAdapter::new(None, RestoreMode::Ok);
    let holder = AdapterHolder::new(Arc::new(adapter));
    let result = connection::restore_blocking(&holder, &path, 0, None);

    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(result.is_ok(), "restored; undeletable file is only logged");
    assert_eq!(probe.calls(), vec!["restore".to_string()]);
    assert_eq!(calls_exact(&probe, "disable"), 0);
}

fn slow_enable_holder(delay: Duration) -> (Arc<AdapterHolder>, Probe) {
    let (mut adapter, probe) = ModelAdapter::new(None, RestoreMode::Ok);
    adapter.enable_delay = delay;
    (Arc::new(AdapterHolder::new(Arc::new(adapter))), probe)
}

fn spawn_enable(
    holder: &Arc<AdapterHolder>,
    path: &std::path::Path,
) -> std::thread::JoinHandle<Result<(), EnableError>> {
    let holder = Arc::clone(holder);
    let path = path.to_path_buf();
    std::thread::spawn(move || connection::enable_blocking(&holder, &path, "127.0.0.1", 1, &[]))
}

#[test]
fn exit_guard_waits_for_in_flight_enable_then_restores() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proxy-snapshot.json");
    let (holder, probe) = slow_enable_holder(Duration::from_millis(400));
    let enabling = spawn_enable(&holder, &path);
    std::thread::sleep(Duration::from_millis(100));

    holder.begin_shutdown();
    connection::restore_blocking(&holder, &path, 0, Some(Duration::from_secs(5))).unwrap();

    assert!(matches!(
        enabling.join().unwrap(),
        Err(EnableError::Cancelled)
    ));
    assert!(!probe.enabled.load(Ordering::SeqCst), "{:?}", probe.calls());
    let calls = probe.calls();
    assert_eq!(calls[0], "enable_start:127.0.0.1:1");
    assert_eq!(calls[1], "enable_end");
    assert!(calls[2].starts_with("disable_owned"), "{calls:?}");
}

#[test]
fn late_enable_after_guard_gave_up_is_undone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proxy-snapshot.json");
    let (holder, probe) = slow_enable_holder(Duration::from_millis(600));
    let enabling = spawn_enable(&holder, &path);
    std::thread::sleep(Duration::from_millis(100));

    holder.begin_shutdown();
    connection::restore_blocking(&holder, &path, 0, Some(Duration::from_millis(50))).unwrap();
    assert!(matches!(
        enabling.join().unwrap(),
        Err(EnableError::Cancelled)
    ));

    assert!(
        !probe.enabled.load(Ordering::SeqCst),
        "enable completed after the guard and was not undone: {:?}",
        probe.calls()
    );
}

#[test]
fn enable_after_shutdown_never_touches_the_os() {
    let dir = tempfile::tempdir().unwrap();
    let (holder, probe) = slow_enable_holder(Duration::ZERO);
    holder.begin_shutdown();
    let result =
        connection::enable_blocking(&holder, &dir.path().join("s.json"), "127.0.0.1", 1, &[]);
    assert!(matches!(result, Err(EnableError::Cancelled)));
    assert!(probe.calls().is_empty());
}

/// MED-3: a restore that can never succeed must not keep xray running.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_stops_child_even_when_restore_always_fails() {
    // Restore fails and the owned-only fallback fails too.
    let (h, _probe) = harness(mock_xray(), RestoreMode::RestoreFails, true, true).await;
    enable(&h).await;
    assert!(h
        .handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .is_some());

    let off = call(&h.handle, IpcCommand::DisableProxy).await;
    match off.last() {
        Some(IpcResponse::Error { error, .. }) => assert_eq!(error.code, "proxy.os_failed"),
        other => panic!("expected os error, got {other:?}"),
    }

    assert!(
        h.handle
            .with_state(|state| state.xray_engine.child_pid())
            .await
            .is_none(),
        "Disconnect must stop xray despite the restore error"
    );
    let (desired, last_error) = h
        .handle
        .with_state(|state| (state.proxy_enabled, state.last_error.clone()))
        .await;
    assert!(desired, "OS proxy still points at Fracture: stays recorded");
    assert_eq!(last_error.map(|e| e.code), Some("proxy.os_failed".into()));
    let status = h.handle.status();
    assert!(!status.engine.running, "{status:?}");

    // The actor is idle afterwards and SaveConfig works.
    let mut config = h.handle.with_state(|state| state.config.clone()).await;
    config.local_port = crate::support::free_port().await;
    let saved = call(&h.handle, IpcCommand::SaveConfig { config }).await;
    assert!(matches!(saved.last(), Some(IpcResponse::Ok)), "{saved:?}");
    let before = h.handle.wakeups();
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        h.handle.wakeups() - before <= 2,
        "actor must be idle, woke {} times",
        h.handle.wakeups() - before
    );
    h.handle.shutdown().await;
}

/// MED-3 part 3: a snapshot that never restores is quarantined on the third startup.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unrecoverable_snapshot_is_quarantined_on_third_startup() {
    let dir = tempfile::tempdir().expect("tempdir");
    // No process env: tests run in parallel threads; inject xray and state dir per InnerState.
    let state_dir = dir.path().join("state");
    std::fs::create_dir_all(&state_dir).unwrap();
    let snapshot = state_dir.join("proxy-snapshot.json");
    std::fs::write(
        &snapshot,
        serde_json::to_vec(&ProxySnapshot::empty()).unwrap(),
    )
    .unwrap();
    let quarantined = state_dir.join("proxy-snapshot.json.failed");

    for attempt in 1..=3u32 {
        let config = AppConfig {
            xray_config_path: Some(dir.path().join("xray.json").to_string_lossy().into_owned()),
            ..Default::default()
        };
        let engine = crate::support::engine(mock_xray(), &config);
        let mut inner = InnerState::with_paths(
            config,
            dir.path().join("config.toml"),
            engine,
            state_dir.clone(),
        );
        inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
        let (adapter, probe) = ModelAdapter::new(None, RestoreMode::RestoreFails);
        inner.set_adapter(Arc::new(adapter));
        let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
        // The first status read happens after startup reconcile ran.
        let _ = handle.status();
        handle.shutdown().await;
        assert!(
            calls_exact(&probe, "restore_failed") >= 1,
            "attempt {attempt}: {:?}",
            probe.calls()
        );
        if attempt < 3 {
            assert!(snapshot.exists(), "attempt {attempt}: kept for retry");
            assert!(!quarantined.exists());
        }
    }
    assert!(!snapshot.exists(), "third failure must stop retrying");
    assert!(quarantined.exists(), "renamed to *.failed");

    // A fourth startup makes no restore attempt at all.
    let config = AppConfig {
        xray_config_path: Some(dir.path().join("xray.json").to_string_lossy().into_owned()),
        ..Default::default()
    };
    let engine = crate::support::engine(mock_xray(), &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.path().join("config.toml"),
        engine,
        state_dir.clone(),
    );
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    let (adapter, probe) = ModelAdapter::new(None, RestoreMode::RestoreFails);
    inner.set_adapter(Arc::new(adapter));
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    handle.shutdown().await;
    // No snapshot restore is attempted; only the exact-match orphan sweep runs.
    assert!(
        probe
            .calls()
            .iter()
            .all(|call| call.starts_with("clear_orphan:")),
        "{:?}",
        probe.calls()
    );
}

/// OS that knows several services; the snapshot file carries the user's values.
struct Os(Mutex<std::collections::BTreeMap<String, String>>);

impl Os {
    fn get(&self, name: &str) -> String {
        self.0.lock().unwrap()[name].clone()
    }
}

struct ServiceAdapter {
    os: Arc<Os>,
    services: Vec<String>,
    path: std::path::PathBuf,
}

impl ServiceAdapter {
    fn endpoint(value: &str) -> proxy_os::model::snapshot::ProxyEndpointSnapshot {
        proxy_os::model::snapshot::ProxyEndpointSnapshot {
            enabled: true,
            host: Some(value.to_owned()),
            port: Some(1),
        }
    }
}

impl SystemProxyAdapter for ServiceAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        if !self.path.exists() {
            let managed = self
                .services
                .iter()
                .map(|name| proxy_os::model::snapshot::ManagedServiceSnapshot {
                    name: name.clone(),
                    http: Self::endpoint(&self.os.get(name)),
                    https: Self::endpoint(&self.os.get(name)),
                    socks: Self::endpoint(&self.os.get(name)),
                    bypass: vec![],
                    macos: None,
                })
                .collect();
            let snapshot = ProxySnapshot {
                managed_services: Some(managed),
                ..ProxySnapshot::empty()
            };
            std::fs::write(&self.path, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        }
        for name in &self.services {
            self.os
                .0
                .lock()
                .unwrap()
                .insert(name.clone(), "fracture".into());
        }
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        Ok(())
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        Ok(ProxyStatusReport::disabled(&self.services))
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        Ok(ProxySnapshot::empty())
    }

    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        for service in snapshot.managed_services.iter().flatten() {
            let value = service.http.host.clone().unwrap_or_default();
            self.os
                .0
                .lock()
                .unwrap()
                .insert(service.name.clone(), value);
        }
        Ok(())
    }

    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore(snapshot)?;
        let _ = std::fs::remove_file(&self.path);
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        for name in &self.services {
            let mut os = self.os.0.lock().unwrap();
            if os[name] == "fracture" {
                os.insert(name.clone(), "off".into());
            }
        }
        Ok(())
    }
}

async fn service_harness(initial: &[&str]) -> (Harness, Arc<Os>) {
    // No process env: tests run in parallel threads; inject xray and state dir per InnerState.
    let dir = tempfile::tempdir().expect("tempdir");
    let inbound = crate::support::reserve_inbound().await;
    let port = inbound.local_addr().unwrap().port();
    let config = AppConfig {
        local_port: port,
        managed_network_services: initial.iter().map(|s| (*s).to_owned()).collect(),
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
    let snapshot_path = inner.proxy_snapshot_path();
    std::fs::create_dir_all(snapshot_path.parent().unwrap()).unwrap();
    let os = Arc::new(Os(Mutex::new(
        [("A", "userA"), ("B", "userB")]
            .into_iter()
            .map(|(k, v)| (k.to_owned(), v.to_owned()))
            .collect(),
    )));
    let factory_os = Arc::clone(&os);
    let factory_path = snapshot_path.clone();
    let factory: proxy_service::state::AdapterFactory = Arc::new(move |config, _dir| {
        Arc::new(ServiceAdapter {
            os: Arc::clone(&factory_os),
            services: config.managed_network_services.clone(),
            path: factory_path.clone(),
        })
    });
    inner.set_adapter_factory(factory);
    inner.refresh_proxy_adapter();
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    (
        Harness {
            _dir: dir,
            handle,
            snapshot_path,
            _inbound: inbound,
            port,
        },
        os,
    )
}

async fn set_services(h: &Harness, services: &[&str]) {
    let mut config = h.handle.with_state(|state| state.config.clone()).await;
    config.managed_network_services = services.iter().map(|s| (*s).to_owned()).collect();
    let saved = call(&h.handle, IpcCommand::SaveConfig { config }).await;
    assert!(matches!(saved.last(), Some(IpcResponse::Ok)), "{saved:?}");
}

/// MED-2: adding a service while connected re-enables with a fresh baseline.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_added_while_connected_is_covered_and_restored() {
    let (h, os) = service_harness(&["A"]).await;
    enable(&h).await;
    assert_eq!(os.get("A"), "fracture");
    assert_eq!(os.get("B"), "userB");

    set_services(&h, &["A", "B"]).await;
    assert_eq!(os.get("A"), "fracture");
    assert_eq!(os.get("B"), "fracture", "new service must follow the proxy");

    let off = call(&h.handle, IpcCommand::DisableProxy).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");
    assert_eq!(os.get("A"), "userA");
    assert_eq!(
        os.get("B"),
        "userB",
        "baseline must include the new service"
    );
    assert!(!h.snapshot_path.exists());
    h.handle.shutdown().await;
}

/// MED-2: a service removed while connected is restored immediately, not left on Fracture.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn service_removed_while_connected_is_restored_immediately() {
    let (h, os) = service_harness(&["A", "B"]).await;
    enable(&h).await;
    assert_eq!(os.get("B"), "fracture");

    set_services(&h, &["A"]).await;
    assert_eq!(os.get("B"), "userB");
    assert_eq!(os.get("A"), "fracture");

    let off = call(&h.handle, IpcCommand::DisableProxy).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");
    assert_eq!(os.get("A"), "userA");
    assert_eq!(os.get("B"), "userB");
    h.handle.shutdown().await;
}

/// LOW-2: backoff restores the OS proxy; the next Ready enables it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backoff_restore_then_reenable_on_next_ready() {
    let (h, probe) = harness(mock_xray(), RestoreMode::Ok, true, false).await;
    enable(&h).await;
    assert_eq!(calls_with(&probe, "enable_start"), 1);

    let pid = h
        .handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .expect("child pid");
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();

    let started = std::time::Instant::now();
    while calls_with(&probe, "enable_start") < 2 {
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "no re-enable: {:?}",
            probe.calls()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let calls = probe.calls();
    let restore = calls.iter().position(|c| c == "restore").expect("restore");
    let second_enable = calls
        .iter()
        .rposition(|c| c.starts_with("enable_start"))
        .unwrap();
    assert!(restore < second_enable, "{calls:?}");
    assert_eq!(calls_exact(&probe, "disable"), 0, "{calls:?}");
    h.handle.shutdown().await;
}

/// MED-1: the exit guard ran without the gate; the late enable is undone to the
/// user's values, not to "off".
struct UserProxyAdapter {
    state: Arc<Mutex<String>>,
    path: std::path::PathBuf,
    enable_delay: Duration,
}

impl SystemProxyAdapter for UserProxyAdapter {
    fn enable(&self, _host: &str, _port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        let snapshot = ProxySnapshot {
            bypass: vec![self.state.lock().unwrap().clone()],
            ..ProxySnapshot::empty()
        };
        std::fs::write(&self.path, serde_json::to_vec(&snapshot).unwrap()).unwrap();
        std::thread::sleep(self.enable_delay);
        *self.state.lock().unwrap() = "fracture".into();
        Ok(())
    }

    fn disable(&self) -> Result<(), OsProxyError> {
        *self.state.lock().unwrap() = "off".into();
        Ok(())
    }

    fn status(&self) -> Result<ProxyStatusReport, OsProxyError> {
        Ok(ProxyStatusReport::disabled(&[]))
    }

    fn snapshot(&self) -> Result<ProxySnapshot, OsProxyError> {
        Ok(ProxySnapshot::empty())
    }

    fn restore(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        *self.state.lock().unwrap() = snapshot.bypass[0].clone();
        Ok(())
    }

    fn restore_and_forget(&self, snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.restore(snapshot)?;
        let _ = std::fs::remove_file(&self.path);
        Ok(())
    }

    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        *self.state.lock().unwrap() = "off".into();
        Ok(())
    }
}

#[test]
fn late_enable_after_guard_gave_up_restores_user_proxy() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("proxy-snapshot.json");
    let os = Arc::new(Mutex::new("10.0.0.1:3128".to_string()));
    let holder = Arc::new(AdapterHolder::new(Arc::new(UserProxyAdapter {
        state: Arc::clone(&os),
        path: path.clone(),
        enable_delay: Duration::from_millis(600),
    })));
    let enabling = spawn_enable(&holder, &path);
    std::thread::sleep(Duration::from_millis(100));

    holder.begin_shutdown();
    connection::restore_blocking(&holder, &path, 0, Some(Duration::from_millis(50))).unwrap();
    assert!(
        path.exists(),
        "guard without the gate must keep the snapshot"
    );
    assert!(matches!(
        enabling.join().unwrap(),
        Err(EnableError::Cancelled)
    ));

    assert_eq!(*os.lock().unwrap(), "10.0.0.1:3128");
    assert!(!path.exists(), "the late-enable undo forgets the snapshot");
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_restart_after_install_is_recorded_and_ends_stream_with_error() {
    use std::os::unix::fs::PermissionsExt;
    let bin_dir = tempfile::tempdir().unwrap();
    let xray = bin_dir.path().join("selfdestruct-xray.sh");
    std::fs::copy(
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/support/fixtures/selfdestruct-xray.sh"),
        &xray,
    )
    .unwrap();
    std::fs::set_permissions(&xray, std::fs::Permissions::from_mode(0o755)).unwrap();

    let (h, _probe) = harness(xray.clone(), RestoreMode::Ok, true, false).await;
    enable(&h).await;
    // Validation during install deletes the binary, so the follow-up restart cannot spawn.
    std::fs::write(format!("{}.armed", xray.display()), "").unwrap();

    let (sink, mut frames) = tokio::sync::mpsc::unbounded_channel();
    let responses = h
        .handle
        .call_with_progress(
            IpcCommand::InstallSubscription {
                source: SubscriptionSource::Inline {
                    body: SAMPLE_VLESS.into(),
                },
            },
            PeerIdentity::privileged_test(),
            Some(sink),
        )
        .await;
    assert!(
        matches!(responses.last(), Some(IpcResponse::Error { .. })),
        "{responses:?}"
    );

    let mut phases = Vec::new();
    while let Ok(frame) = frames.try_recv() {
        if let IpcResponse::Progress { progress } = frame {
            phases.push(progress.phase);
        }
    }
    assert!(
        !phases.contains(&SubscriptionProgressPhase::Done),
        "Done sent despite failed restart: {phases:?}"
    );
    assert_eq!(phases.last(), Some(&SubscriptionProgressPhase::Error));

    let last_error = h
        .handle
        .with_state(|state| state.config.subscription_metadata.last_error.clone())
        .await;
    assert!(last_error.is_some(), "restart failure must reach the UI");
    h.handle.shutdown().await;
}

fn orphan_env(port: u16) -> (tempfile::TempDir, StrategyEnv) {
    let dir = tempfile::tempdir().unwrap();
    let config = AppConfig {
        local_port: port,
        ..Default::default()
    };
    let env = StrategyEnv::new(&config, dir.path().join("state"));
    std::fs::create_dir_all(&env.state_dir).unwrap();
    (dir, env)
}

#[test]
fn startup_reconcile_without_snapshot_clears_loopback_orphan() {
    let (_dir, env) = orphan_env(12_345);
    let (adapter, probe) = ModelAdapter::new(None, RestoreMode::Ok);
    probe.enabled.store(true, Ordering::SeqCst);
    let strategy = SystemProxy::new(Arc::new(AdapterHolder::new(Arc::new(adapter))));
    assert!(!env.proxy_snapshot_path().exists());

    let first = strategy.reconcile_on_startup(&env).unwrap();
    let second = strategy.reconcile_on_startup(&env).unwrap();

    assert_eq!(first, Reconciled::Restored);
    assert_eq!(second, Reconciled::Clean, "idempotent");
    assert!(!probe.enabled.load(Ordering::SeqCst));
    assert_eq!(calls_with(&probe, "clear_orphan:127.0.0.1:12345"), 2);
    assert_eq!(calls_exact(&probe, "disable"), 0, "{:?}", probe.calls());
}

#[test]
fn startup_reconcile_without_snapshot_and_without_orphan_is_clean() {
    let (_dir, env) = orphan_env(12_345);
    let (adapter, probe) = ModelAdapter::new(None, RestoreMode::Ok);
    let strategy = SystemProxy::new(Arc::new(AdapterHolder::new(Arc::new(adapter))));

    assert_eq!(
        strategy.reconcile_on_startup(&env).unwrap(),
        Reconciled::Clean
    );
    assert_eq!(calls_exact(&probe, "disable"), 0);
    assert_eq!(calls_with(&probe, "restore"), 0);
}

#[test]
fn disconnect_without_snapshot_clears_loopback_orphan() {
    let (_dir, env) = orphan_env(12_345);
    let (adapter, probe) = ModelAdapter::new(None, RestoreMode::Ok);
    probe.enabled.store(true, Ordering::SeqCst);
    let strategy = SystemProxy::new(Arc::new(AdapterHolder::new(Arc::new(adapter))));

    strategy.disconnect(&env, None).unwrap();

    assert!(!probe.enabled.load(Ordering::SeqCst));
    assert_eq!(
        probe.calls(),
        vec!["clear_orphan:127.0.0.1:12345".to_string()]
    );
}

#[derive(Clone, Default)]
struct LogCapture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for LogCapture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl<'a> tracing_subscriber::fmt::MakeWriter<'a> for LogCapture {
    type Writer = LogCapture;
    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_restore_logs_completion_and_clears() {
    // Global default: the actor runs on runtime worker threads. This is the only
    // test in this binary that installs a subscriber.
    let capture = LogCapture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_writer(capture.clone())
        .with_ansi(false)
        .finish();
    let _ = tracing::subscriber::set_global_default(subscriber);

    let (h, probe) = harness(mock_xray(), RestoreMode::Ok, true, false).await;
    enable(&h).await;
    h.handle.shutdown().await;

    assert!(!probe.enabled.load(Ordering::SeqCst), "{:?}", probe.calls());
    let logged = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(
        logged.contains("shutdown restore complete") && logged.contains("elapsed_ms"),
        "{logged}"
    );
}
