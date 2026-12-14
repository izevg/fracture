//! BE-10b: ConnectionStrategy {SystemProxy, Tunnel} driven through the real actor with a
//! fake `TunnelRouteAdapter`, a fake interface probe, a fake system-proxy adapter and the
//! mock xray script. The proxy-os snapshot/apply/restore logic runs for real.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proxy_core::config::model::TunnelSettings;
use proxy_core::state::status::TunnelDnsDegraded;
use proxy_core::{
    AppConfig, ConnectionMode, IpcCommand, IpcErrorKind, IpcResponse, ServiceState,
    SubscriptionSource,
};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};
use proxy_os::route::{RouteApplyResult, RouteDeleteResult, RouteEntry};
use proxy_os::{
    PhysicalRoute, TunnelRouteAdapter, TunnelRouteSnapshot, TunnelSnapshotState,
    TUNNEL_SNAPSHOT_VERSION,
};
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::ipc::handler::handle_command;
use proxy_service::runtime::supervisor::SupervisorConfig;
use proxy_service::state::InnerState;
use proxy_service::strategy::{InterfaceProbe, StrategySet, SystemProxy, Tunnel};
use tokio::net::TcpListener;

const TUN: &str = "utun10";
const SERVER_IP: &str = "192.0.2.10";
const LINK: &str =
    "vless://uuid@192.0.2.10:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

type Log = Arc<Mutex<Vec<String>>>;

struct FakeRoutes {
    log: Log,
    physical: Arc<Mutex<String>>,
    gateway_v4: Arc<Mutex<Option<std::net::Ipv4Addr>>>,
    fail_add: Arc<AtomicBool>,
    fail_delete: Arc<AtomicBool>,
}

impl TunnelRouteAdapter for FakeRoutes {
    fn physical_default(&self, exclude: Option<&str>) -> Result<PhysicalRoute, OsProxyError> {
        self.log.lock().unwrap().push(format!(
            "routes:physical_default:{}",
            exclude.unwrap_or("-")
        ));
        Ok(PhysicalRoute {
            interface: self.physical.lock().unwrap().clone(),
            gateway_v4: *self.gateway_v4.lock().unwrap(),
            gateway_v6: None,
        })
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        if self.fail_add.load(Ordering::SeqCst) {
            return Err(OsProxyError::OperationFailed(
                "simulated add failure".into(),
            ));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("routes:add:{}", entry.destination));
        Ok(RouteApplyResult::Added)
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        if self.fail_delete.load(Ordering::SeqCst) {
            return Err(OsProxyError::OperationFailed(
                "simulated delete failure".into(),
            ));
        }
        self.log
            .lock()
            .unwrap()
            .push(format!("routes:delete:{}", entry.destination));
        Ok(RouteDeleteResult::Deleted)
    }

    fn restore_dns(&self, _dns: &proxy_os::DnsSnapshot) -> Result<(), OsProxyError> {
        self.log.lock().unwrap().push("routes:restore_dns".into());
        Ok(())
    }
}

struct FakeProbe(Arc<AtomicBool>);

impl InterfaceProbe for FakeProbe {
    fn exists(&self, _name: &str) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

struct FakeProxy(Log);

impl SystemProxyAdapter for FakeProxy {
    fn enable(&self, _host: &str, port: u16, _bypass: &[String]) -> Result<(), OsProxyError> {
        self.0.lock().unwrap().push(format!("proxy:enable:{port}"));
        Ok(())
    }
    fn disable(&self) -> Result<(), OsProxyError> {
        self.0.lock().unwrap().push("proxy:disable".into());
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
        self.0.lock().unwrap().push("proxy:restore".into());
        Ok(())
    }
    fn restore_and_forget(&self, _snapshot: &ProxySnapshot) -> Result<(), OsProxyError> {
        self.0.lock().unwrap().push("proxy:restore".into());
        Ok(())
    }
    fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), OsProxyError> {
        self.0.lock().unwrap().push("proxy:disable_owned".into());
        Ok(())
    }
}

struct Harness {
    config_path: PathBuf,
    _dir: tempfile::TempDir,
    _inbound: TcpListener,
    handle: ServiceHandle,
    log: Log,
    interface_up: Arc<AtomicBool>,
    physical: Arc<Mutex<String>>,
    gateway_v4: Arc<Mutex<Option<std::net::Ipv4Addr>>>,
    fail_add: Arc<AtomicBool>,
    fail_delete: Arc<AtomicBool>,
    state_dir: PathBuf,
    xray_config: PathBuf,
}

impl Harness {
    fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn count(&self, prefix: &str) -> usize {
        self.calls()
            .iter()
            .filter(|c| c.starts_with(prefix))
            .count()
    }

    fn snapshot_path(&self) -> PathBuf {
        self.state_dir.join("tunnel-snapshot.json")
    }

    async fn call(&self, command: IpcCommand) -> Vec<IpcResponse> {
        handle_command(
            self.handle.clone(),
            command,
            &PeerIdentity::privileged_test(),
        )
        .await
    }

    async fn connect(&self, mode: Option<ConnectionMode>) -> IpcResponse {
        self.call(IpcCommand::Connect {
            mode,
            allow_relay_fallback: None,
            preferred_binding_id: None,
        })
        .await
        .pop()
        .expect("response")
    }

    async fn wait_for(&self, what: &str, condition: impl Fn(&Harness) -> bool) {
        let started = Instant::now();
        while !condition(self) {
            assert!(
                started.elapsed() < Duration::from_secs(5),
                "timed out waiting for {what}; calls={:?} status={:?}",
                self.calls(),
                self.handle.status()
            );
            tokio::time::sleep(Duration::from_millis(15)).await;
        }
    }

    fn config_json(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(&self.xray_config).expect("xray config"))
            .expect("xray config json")
    }

    fn has_tun_inbound(&self) -> bool {
        self.config_json()["inbounds"]
            .as_array()
            .is_some_and(|inbounds| {
                inbounds
                    .iter()
                    .any(|i| i["tag"] == proxy_core::consts::net::TUNNEL_INBOUND_TAG)
            })
    }
}

fn mock_xray() -> PathBuf {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/support/fixtures/mock-xray.sh");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
    }
    path
}

struct Options {
    mode: ConnectionMode,
    interface_up: bool,
    leftover_snapshot: bool,
    install_subscription: bool,
    supported: Option<Vec<ConnectionMode>>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            mode: ConnectionMode::Tunnel,
            interface_up: true,
            leftover_snapshot: false,
            install_subscription: true,
            supported: None,
        }
    }
}

async fn harness(options: Options) -> Harness {
    // No process env: tests run in parallel threads; inject xray and state dir per InnerState.
    let dir = tempfile::tempdir().expect("tempdir");
    let state_dir = dir.path().join("state");
    let inbound = crate::support::reserve_inbound().await;
    let port = inbound.local_addr().expect("addr").port();
    let xray_config = dir.path().join("xray-config.json");

    let config = AppConfig {
        local_port: port,
        xray_config_path: Some(xray_config.to_string_lossy().into_owned()),
        connection_mode: options.mode,
        tunnel: TunnelSettings {
            interface_name: Some(TUN.into()),
            ..TunnelSettings::default()
        },
        ..Default::default()
    };

    let log: Log = Arc::default();
    let interface_up = Arc::new(AtomicBool::new(options.interface_up));
    let physical = Arc::new(Mutex::new("en0".to_string()));
    let gateway_v4 = Arc::new(Mutex::new(Some("192.168.1.1".parse().unwrap())));
    let fail_add = Arc::new(AtomicBool::new(false));
    let fail_delete = Arc::new(AtomicBool::new(false));

    if options.leftover_snapshot {
        std::fs::create_dir_all(&state_dir).expect("state dir");
        let leftover = TunnelRouteSnapshot {
            version: TUNNEL_SNAPSHOT_VERSION,
            physical: PhysicalRoute {
                interface: "en0".into(),
                gateway_v4: Some("192.168.1.1".parse().unwrap()),
                gateway_v6: None,
            },
            added_routes: vec![RouteEntry {
                destination: "0.0.0.0/1".parse().unwrap(),
                gateway: None,
                interface: Some(TUN.into()),
                metric: Some(0),
                preexisting: false,
                blackhole: false,
                step: proxy_os::route::RouteStep::Done,
            }],
            dns: proxy_os::DnsSnapshot::Empty,
            created_at_ms: 1,
            state: TunnelSnapshotState::Applied,
            plan: None,
        };
        proxy_os::save_tunnel_snapshot(&state_dir.join("tunnel-snapshot.json"), &leftover)
            .expect("seed snapshot");
    }

    let engine = crate::support::engine(mock_xray(), &config);
    let config_path = dir.path().join("config.toml");
    let mut inner = InnerState::with_paths(config, config_path.clone(), engine, state_dir.clone());
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    inner.set_adapter(Arc::new(FakeProxy(Arc::clone(&log))));
    let routes: Arc<dyn TunnelRouteAdapter> = Arc::new(FakeRoutes {
        log: Arc::clone(&log),
        physical: Arc::clone(&physical),
        gateway_v4: Arc::clone(&gateway_v4),
        fail_add: Arc::clone(&fail_add),
        fail_delete: Arc::clone(&fail_delete),
    });
    let probe: Arc<dyn InterfaceProbe> = Arc::new(FakeProbe(Arc::clone(&interface_up)));
    let supported = options.supported.clone();
    inner.set_strategy_factory(Arc::new(move |holder, active| {
        let set = StrategySet::new(
            Arc::new(SystemProxy::new(Arc::clone(holder))),
            Arc::new(Tunnel::new(Arc::clone(&routes), Arc::clone(&probe))),
            active,
        );
        match &supported {
            Some(modes) => set.with_supported(modes.clone()),
            None => set,
        }
    }));
    let state_dir = inner.state_dir.clone();
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    let harness = Harness {
        _dir: dir,
        _inbound: inbound,
        handle,
        log,
        interface_up,
        physical,
        gateway_v4,
        fail_add,
        fail_delete,
        state_dir,
        xray_config,
        config_path,
    };
    if options.install_subscription {
        let installed = harness
            .call(IpcCommand::InstallSubscription {
                source: SubscriptionSource::Inline { body: LINK.into() },
            })
            .await;
        assert!(
            matches!(installed.last(), Some(IpcResponse::Subscription { .. })),
            "install: {installed:?}"
        );
    }
    harness
}

fn is_ok(response: &IpcResponse) -> bool {
    matches!(response, IpcResponse::Ok)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_snapshots_then_applies_routes_after_interface_is_up() {
    let h = harness(Options::default()).await;
    let response = h.connect(Some(ConnectionMode::Tunnel)).await;
    assert!(is_ok(&response), "{response:?}");

    let calls = h.calls();
    let first_add = calls
        .iter()
        .position(|c| c.starts_with("routes:add:"))
        .expect("routes added");
    let physical = calls
        .iter()
        .position(|c| c.starts_with("routes:physical_default:-"))
        .expect("physical default resolved in prepare");
    assert!(physical < first_add, "{calls:?}");
    assert!(
        h.count("proxy:") == 0,
        "no system proxy in tunnel mode: {calls:?}"
    );
    for expected in [
        format!("routes:add:{SERVER_IP}/32"),
        "routes:add:0.0.0.0/1".into(),
        "routes:add:128.0.0.0/1".into(),
    ] {
        assert!(calls.contains(&expected), "{expected} missing in {calls:?}");
    }

    let snapshot: TunnelRouteSnapshot =
        serde_json::from_slice(&std::fs::read(h.snapshot_path()).expect("snapshot file"))
            .expect("snapshot json");
    assert_eq!(snapshot.state, TunnelSnapshotState::Applied);
    assert_eq!(snapshot.physical.interface, "en0");

    let config = h.config_json();
    assert!(h.has_tun_inbound());
    assert!(
        config.to_string().contains("\"interface\":\"en0\""),
        "outbounds must bind to the physical interface: {config}"
    );

    let status = h.handle.status();
    assert_eq!(status.mode, ConnectionMode::Tunnel);
    let tunnel = status.tunnel.expect("tunnel status");
    assert_eq!(tunnel.interface.as_deref(), Some(TUN));
    assert_eq!(tunnel.physical_interface.as_deref(), Some("en0"));
    assert!(tunnel.routes_applied);
    // The fake adapter captures no DNS: connected, but the status says why DNS is degraded.
    assert!(!tunnel.dns_overridden);
    assert_eq!(tunnel.last_error, None, "{tunnel:?}");
    assert_eq!(
        tunnel.dns_degraded,
        Some(TunnelDnsDegraded::NoManagedService),
        "{tunnel:?}"
    );
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn interface_up_timeout_restores_and_reports_engine_error() {
    let h = harness(Options {
        interface_up: false,
        ..Options::default()
    })
    .await;
    let response = h.connect(None).await;
    match response {
        IpcResponse::Error { kind, .. } => assert_eq!(kind, IpcErrorKind::Engine),
        other => panic!("expected engine error, got {other:?}"),
    }
    assert_eq!(h.count("routes:add:"), 0, "{:?}", h.calls());
    assert!(!h.snapshot_path().exists());
    let status = h.handle.status();
    assert!(status.tunnel.is_none());
    assert!(!status.engine.running, "xray must be stopped: {status:?}");
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn route_apply_failure_leaves_nothing_behind() {
    let h = harness(Options::default()).await;
    h.fail_add.store(true, Ordering::SeqCst);
    let response = h.connect(None).await;
    match response {
        IpcResponse::Error { kind, .. } => assert_eq!(kind, IpcErrorKind::OsAdapter),
        other => panic!("expected os adapter error, got {other:?}"),
    }
    assert!(!h.snapshot_path().exists());
    assert!(!h.handle.status().engine.running);
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_restores_every_route_and_deletes_the_snapshot() {
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));
    let added = h.count("routes:add:");
    assert!(added > 0);

    let off = h.call(IpcCommand::Disconnect).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");
    assert_eq!(h.count("routes:delete:"), added, "{:?}", h.calls());
    assert_eq!(h.count("routes:restore_dns"), 1);
    assert!(!h.snapshot_path().exists());
    let status = h.handle.status();
    assert!(status.tunnel.is_none());
    assert!(!status.engine.running);
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_restores_routes() {
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));
    let added = h.count("routes:add:");
    h.handle.shutdown().await;
    assert_eq!(h.count("routes:delete:"), added, "{:?}", h.calls());
    assert!(!h.snapshot_path().exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn xray_crash_restores_routes_then_reapplies_after_restart() {
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));
    let added = h.count("routes:add:");
    let pid = h
        .handle
        .with_state(|state| state.xray_engine.child_pid())
        .await
        .expect("child pid");
    let _ = std::process::Command::new("kill")
        .args(["-9", &pid.to_string()])
        .status();

    h.wait_for("routes restored after crash", |h| {
        h.count("routes:delete:") >= added
    })
    .await;
    h.wait_for("routes re-applied after restart", |h| {
        h.count("routes:add:") >= added * 2
            && h.handle.status().tunnel.is_some_and(|t| t.routes_applied)
    })
    .await;
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_reconcile_restores_a_leftover_snapshot_even_in_proxy_mode() {
    let h = harness(Options {
        mode: ConnectionMode::Proxy,
        leftover_snapshot: true,
        install_subscription: false,
        ..Options::default()
    })
    .await;
    assert_eq!(h.count("routes:delete:0.0.0.0/1"), 1, "{:?}", h.calls());
    assert!(!h.snapshot_path().exists());
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn mode_switch_disconnects_old_then_connects_new() {
    let h = harness(Options {
        mode: ConnectionMode::Proxy,
        ..Options::default()
    })
    .await;
    assert!(is_ok(&h.connect(None).await));
    assert_eq!(h.count("proxy:enable"), 1, "{:?}", h.calls());
    assert!(!h.has_tun_inbound());

    assert!(is_ok(&h.connect(Some(ConnectionMode::Tunnel)).await));
    let calls = h.calls();
    let restore = calls
        .iter()
        .position(|c| c == "proxy:disable_owned" || c == "proxy:restore")
        .expect("proxy restored before tunnel");
    let first_add = calls
        .iter()
        .position(|c| c.starts_with("routes:add:"))
        .expect("tunnel up");
    assert!(restore < first_add, "{calls:?}");
    assert_eq!(h.handle.status().mode, ConnectionMode::Tunnel);
    assert!(h.has_tun_inbound());

    let tunnel_adds = h.count("routes:add:");
    assert!(is_ok(&h.connect(Some(ConnectionMode::Proxy)).await));
    let calls = h.calls();
    assert_eq!(h.count("routes:delete:"), tunnel_adds, "{calls:?}");
    let last_delete = calls
        .iter()
        .rposition(|c| c.starts_with("routes:delete:"))
        .unwrap();
    let second_enable = calls
        .iter()
        .rposition(|c| c.starts_with("proxy:enable"))
        .unwrap();
    assert!(last_delete < second_enable, "{calls:?}");
    assert_eq!(h.count("proxy:enable"), 2);
    assert!(
        !h.has_tun_inbound(),
        "proxy mode must not keep the tun inbound"
    );
    let status = h.handle.status();
    assert_eq!(status.mode, ConnectionMode::Proxy);
    assert!(status.tunnel.is_none());
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn physical_interface_change_reapplies_routes_and_rebinds_xray() {
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));
    let added = h.count("routes:add:");
    assert!(h
        .config_json()
        .to_string()
        .contains("\"interface\":\"en0\""));

    *h.physical.lock().unwrap() = "en1".into();

    h.wait_for("re-bind to en1", |h| {
        h.handle
            .status()
            .tunnel
            .is_some_and(|t| t.routes_applied && t.physical_interface.as_deref() == Some("en1"))
            && h.count("routes:add:") >= added * 2
    })
    .await;
    assert!(h.count("routes:delete:") >= added, "{:?}", h.calls());
    let config = h.config_json().to_string();
    assert!(config.contains("\"interface\":\"en1\""), "{config}");
    assert!(!config.contains("\"interface\":\"en0\""), "{config}");
    h.interface_up.store(true, Ordering::SeqCst);
    h.handle.shutdown().await;
}

async fn connect_and_move_gateway_on_same_interface(
    new_gw: std::net::Ipv4Addr,
) -> (Harness, IpcResponse, usize) {
    let h = harness(Options::default()).await;
    let initial_connect = h.connect(None).await;
    let added = h.count("routes:add:");

    // Switch Wi-Fi gateway on the same `en0` interface.
    *h.gateway_v4.lock().unwrap() = Some(new_gw);
    h.wait_for("re-apply routes for new gateway on en0", |h| {
        h.count("routes:delete:") >= added
            && h.count("routes:add:") >= added * 2
            && proxy_os::load_tunnel_snapshot(&h.snapshot_path())
                .ok()
                .flatten()
                .is_some_and(|snap| snap.physical.gateway_v4 == Some(new_gw))
    })
    .await;
    (h, initial_connect, added)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_interface_gateway_change_reapplies_routes_with_new_gateway() {
    let new_gw: std::net::Ipv4Addr = "172.20.10.1".parse().unwrap();
    let (h, initial_connect, _added) = connect_and_move_gateway_on_same_interface(new_gw).await;

    let snapshot = proxy_os::load_tunnel_snapshot(&h.snapshot_path())
        .expect("read snapshot")
        .expect("snapshot exists");
    let server_route = snapshot
        .added_routes
        .iter()
        .find(|entry| entry.destination.addr().to_string() == SERVER_IP)
        .expect("server host route persisted");
    assert!(is_ok(&initial_connect));
    assert_eq!(server_route.gateway, Some(std::net::IpAddr::V4(new_gw)));
    assert_eq!(snapshot.physical.interface, "en0");
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn same_interface_gateway_change_does_not_retrigger_after_commit() {
    let new_gw: std::net::Ipv4Addr = "172.20.10.1".parse().unwrap();
    let (h, initial_connect, _added) = connect_and_move_gateway_on_same_interface(new_gw).await;
    let adds_after_commit = h.count("routes:add:");
    let polls_after_commit = h.count("routes:physical_default:");

    h.wait_for("several quiet physical_default polls after commit", |h| {
        h.count("routes:physical_default:") >= polls_after_commit + 4
    })
    .await;
    let adds_after_quiet_polls = h.count("routes:add:");

    assert!(is_ok(&initial_connect));
    assert_eq!(adds_after_quiet_polls, adds_after_commit);
    h.handle.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn physical_change_restore_failure_retries_next_poll() {
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));
    let added = h.count("routes:add:");

    h.fail_delete.store(true, Ordering::SeqCst);
    *h.physical.lock().unwrap() = "en1".into();
    h.wait_for("restore failure surfaced", |h| {
        h.count("routes:delete:") == 0
            && h.handle
                .status()
                .tunnel
                .is_some_and(|t| t.last_error.is_some())
    })
    .await;
    // Not committed: still the interface the routes are actually on.
    let tunnel = h.handle.status().tunnel.expect("tunnel status");
    assert_eq!(tunnel.physical_interface.as_deref(), Some("en0"));
    assert!(h
        .config_json()
        .to_string()
        .contains("\"interface\":\"en0\""));

    h.fail_delete.store(false, Ordering::SeqCst);
    h.wait_for("retry commits en1", |h| {
        h.handle
            .status()
            .tunnel
            .is_some_and(|t| t.routes_applied && t.physical_interface.as_deref() == Some("en1"))
            && h.count("routes:add:") >= added * 2
    })
    .await;
    assert!(h
        .config_json()
        .to_string()
        .contains("\"interface\":\"en1\""));
    h.handle.shutdown().await;
}

/// Read-only directory until dropped (so the tempdir can be cleaned up even on panic).
#[cfg(unix)]
struct ReadOnlyDir(PathBuf);

#[cfg(unix)]
impl ReadOnlyDir {
    fn lock(dir: &std::path::Path) -> Self {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o555)).expect("chmod ro");
        Self(dir.to_path_buf())
    }
}

#[cfg(unix)]
impl Drop for ReadOnlyDir {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o755));
    }
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn physical_rebind_regenerate_failure_enters_supervisor_retry() {
    // root bypasses mode bits, so the injected write failure would never happen and the
    // test would wait for the give-up timeout.
    // SAFETY: geteuid has no preconditions and cannot fail.
    if unsafe { libc::geteuid() } == 0 {
        eprintln!("skipped: running as root, 0o555 does not block writes");
        return;
    }
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));

    // A read-only config directory makes the atomic rewrite (temp file) fail every time.
    // (A directory at the config path is not deterministic: the writer renames it to a
    // per-second backup name and succeeds whenever the clock second changed.)
    let _read_only = ReadOnlyDir::lock(h.xray_config.parent().expect("config dir"));
    *h.physical.lock().unwrap() = "en1".into();

    // Retries keep failing (config dir stays read-only) until the supervisor gives up:
    // the end state is an observable Error, never Running without a tunnel.
    h.wait_for("supervisor gives up with an error", |h| {
        let status = h.handle.status();
        status.service.state == ServiceState::Error
            && status.service.last_error.is_some()
            && !status.engine.running
    })
    .await;
    let status = h.handle.status();
    assert!(
        status.tunnel.as_ref().is_none_or(|t| !t.routes_applied),
        "routes must stay restored: {status:?}"
    );
    assert!(!status.proxy.enabled);
    h.handle.shutdown().await;
}

/// RC-S regression: the tray sends `Connect{None}`; the persisted Tunnel mode must start
/// the Tunnel strategy and must not be rewritten to Proxy.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_without_mode_follows_persisted_tunnel() {
    let h = harness(Options::default()).await;
    assert!(is_ok(&h.connect(None).await));
    assert!(h.count("routes:add:") > 0, "{:?}", h.calls());
    assert_eq!(h.count("proxy:enable"), 0, "{:?}", h.calls());
    assert_eq!(h.handle.status().mode, ConnectionMode::Tunnel);
    let on_disk = std::fs::read_to_string(&h.config_path).unwrap_or_default();
    assert!(
        !on_disk.contains("connection_mode = \"proxy\""),
        "{on_disk}"
    );
    h.handle.shutdown().await;
}

/// Unsupported persisted mode: typed refusal, nothing started, config file untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connect_in_unsupported_persisted_mode_fails_closed() {
    let h = harness(Options {
        supported: Some(vec![ConnectionMode::Proxy]),
        ..Options::default()
    })
    .await;
    let before = std::fs::read_to_string(&h.config_path).ok();
    let response = h.connect(None).await;
    match response {
        IpcResponse::Error {
            kind, ref error, ..
        } => {
            assert_eq!(kind, IpcErrorKind::Unsupported);
            assert_eq!(error.code, "connect.mode_unsupported_on_platform");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
    assert!(h.calls().is_empty(), "{:?}", h.calls());
    assert!(!h.has_tun_inbound());
    assert_eq!(std::fs::read_to_string(&h.config_path).ok(), before);
    assert_eq!(h.handle.status().mode, ConnectionMode::Tunnel);
    h.handle.shutdown().await;
}

async fn save_mode(h: &Harness, mode: ConnectionMode) -> IpcResponse {
    let mut config = match h.call(IpcCommand::GetConfig).await.pop() {
        Some(IpcResponse::Config { config }) => config,
        other => panic!("expected Config, got {other:?}"),
    };
    config.connection_mode = mode;
    h.call(IpcCommand::SaveConfig { config })
        .await
        .pop()
        .expect("response")
}

fn assert_unsupported(response: &IpcResponse) {
    match response {
        IpcResponse::Error { kind, error, .. } => {
            assert_eq!(*kind, IpcErrorKind::Unsupported);
            assert_eq!(error.code, "connect.mode_unsupported_on_platform");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

/// D-1 (g): SaveConfig into an unsupported mode while connected leaves the session,
/// OS proxy and config file untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn save_config_unsupported_mode_while_connected_changes_nothing() {
    let h = harness(Options {
        mode: ConnectionMode::Proxy,
        supported: Some(vec![ConnectionMode::Proxy]),
        ..Options::default()
    })
    .await;
    assert!(is_ok(&h.connect(None).await));
    let calls_before = h.calls();
    let file_before = std::fs::read(&h.config_path).ok();

    assert_unsupported(&save_mode(&h, ConnectionMode::Tunnel).await);

    assert_eq!(h.calls(), calls_before);
    assert_eq!(std::fs::read(&h.config_path).ok(), file_before);
    let status = h.handle.status();
    assert_eq!(status.mode, ConnectionMode::Proxy);
    assert!(status.proxy.enabled);
    h.handle.shutdown().await;
}

/// D-1 (h): same while disconnected; the mode is never persisted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn save_config_unsupported_mode_while_disconnected_is_not_persisted() {
    let h = harness(Options {
        mode: ConnectionMode::Proxy,
        supported: Some(vec![ConnectionMode::Proxy]),
        ..Options::default()
    })
    .await;
    let file_before = std::fs::read(&h.config_path).ok();

    assert_unsupported(&save_mode(&h, ConnectionMode::Tunnel).await);

    assert!(h.calls().is_empty(), "{:?}", h.calls());
    assert_eq!(std::fs::read(&h.config_path).ok(), file_before);
    assert_eq!(h.handle.status().mode, ConnectionMode::Proxy);
    h.handle.shutdown().await;
}

fn bypass_entry(value: &str) -> proxy_core::BypassEntry {
    proxy_core::BypassEntry {
        id: uuid::Uuid::new_v4(),
        enabled: true,
        comment: None,
        value: value.into(),
        kind: proxy_core::RuleKind::Domain,
    }
}

async fn save_with_bypass(h: &Harness) -> IpcResponse {
    let mut config = match h.call(IpcCommand::GetConfig).await.pop() {
        Some(IpcResponse::Config { config }) => config,
        other => panic!("expected Config, got {other:?}"),
    };
    config.bypass.push(bypass_entry("saved.example"));
    h.call(IpcCommand::SaveConfig { config })
        .await
        .pop()
        .expect("response")
}

/// D-6 (j): persisted mode unsupported on this platform but UNCHANGED -> SaveConfig
/// succeeds, other fields persist, nothing is started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn save_config_unchanged_unsupported_mode_persists_other_fields() {
    let h = harness(Options {
        mode: ConnectionMode::Proxy,
        supported: Some(vec![ConnectionMode::Tunnel]),
        ..Options::default()
    })
    .await;
    assert!(!matches!(
        save_with_bypass(&h).await,
        IpcResponse::Error { .. }
    ));
    assert!(h.calls().is_empty(), "{:?}", h.calls());
    let on_disk = std::fs::read_to_string(&h.config_path).unwrap_or_default();
    assert!(on_disk.contains("saved.example"), "{on_disk}");
    assert_eq!(h.handle.status().mode, ConnectionMode::Proxy);
    h.handle.shutdown().await;
}

/// D-6 (k): legacy persisted Tunnel on a Proxy-only platform: save keeps working,
/// Connect still fails closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn save_config_legacy_tunnel_persists_but_connect_fails_closed() {
    let h = harness(Options {
        mode: ConnectionMode::Tunnel,
        supported: Some(vec![ConnectionMode::Proxy]),
        ..Options::default()
    })
    .await;
    assert!(!matches!(
        save_with_bypass(&h).await,
        IpcResponse::Error { .. }
    ));
    let on_disk = std::fs::read_to_string(&h.config_path).unwrap_or_default();
    assert!(on_disk.contains("saved.example"), "{on_disk}");
    assert_unsupported(&h.connect(None).await);
    assert!(h.calls().is_empty(), "{:?}", h.calls());
    h.handle.shutdown().await;
}

type ConnectResult =
    Result<proxy_service::strategy::ConnectProgress, proxy_service::strategy::ConnectError>;
type ResolverFn = Arc<dyn Fn(&[String]) -> Vec<std::net::IpAddr> + Send + Sync>;
type DeleteOutcomeMap =
    Arc<Mutex<std::collections::HashMap<String, Result<RouteDeleteResult, OsProxyError>>>>;

const DOMAIN_LINK: &str = "vless://uuid@vpn.example.test:443#test";
const REPLACEMENT_LINK: &str = "vless://uuid@replacement.example.test:443#rep";

/// Branchless keyed route double for direct `Tunnel` strategy tests.
struct KeyedRoutes {
    log: Log,
    physical: Arc<Mutex<String>>,
    delete_outcomes: DeleteOutcomeMap,
}

impl TunnelRouteAdapter for KeyedRoutes {
    fn physical_default(&self, exclude: Option<&str>) -> Result<PhysicalRoute, OsProxyError> {
        let tag = exclude.unwrap_or("-");
        self.log
            .lock()
            .unwrap()
            .push(format!("routes:physical_default:{tag}"));
        Ok(PhysicalRoute {
            interface: self.physical.lock().unwrap().clone(),
            gateway_v4: Some("192.168.1.1".parse().unwrap()),
            gateway_v6: None,
        })
    }

    fn add_route(&self, entry: &RouteEntry) -> Result<RouteApplyResult, OsProxyError> {
        let dest = entry.destination;
        self.log.lock().unwrap().push(format!("routes:add:{dest}"));
        Ok(RouteApplyResult::Added)
    }

    fn delete_route(&self, entry: &RouteEntry) -> Result<RouteDeleteResult, OsProxyError> {
        let dest = entry.destination.to_string();
        let outcome = self
            .delete_outcomes
            .lock()
            .unwrap()
            .get(&dest)
            .cloned()
            .unwrap_or(Ok(RouteDeleteResult::Deleted));
        outcome.inspect(|_| {
            self.log
                .lock()
                .unwrap()
                .push(format!("routes:delete:{dest}"))
        })
    }

    fn restore_dns(&self, _dns: &proxy_os::DnsSnapshot) -> Result<(), OsProxyError> {
        self.log.lock().unwrap().push("routes:restore_dns".into());
        Ok(())
    }
}

struct DirectTunnelHarness {
    _dir: tempfile::TempDir,
    env: proxy_service::strategy::StrategyEnv,
    tunnel: Arc<Tunnel>,
    log: Log,
    physical: Arc<Mutex<String>>,
    resolved: Arc<Mutex<Vec<std::net::IpAddr>>>,
    resolver: Arc<Mutex<ResolverFn>>,
    resolver_inputs: Arc<Mutex<Vec<Vec<String>>>>,
    delete_outcomes: DeleteOutcomeMap,
}

impl DirectTunnelHarness {
    fn new(initial_ips: Vec<std::net::IpAddr>) -> Self {
        let dir = tempfile::tempdir().expect("tempdir");
        let log: Log = Arc::default();
        let physical = Arc::new(Mutex::new("en0".to_string()));
        let resolved = Arc::new(Mutex::new(initial_ips));
        let resolver_inputs: Arc<Mutex<Vec<Vec<String>>>> = Arc::default();
        let delete_outcomes: DeleteOutcomeMap = Arc::default();
        let resolved_cb = Arc::clone(&resolved);
        let initial_resolver: ResolverFn =
            Arc::new(move |_links| resolved_cb.lock().unwrap().clone());
        let resolver = Arc::new(Mutex::new(initial_resolver));
        let resolver_slot = Arc::clone(&resolver);
        let inputs_cb = Arc::clone(&resolver_inputs);
        let routes: Arc<dyn TunnelRouteAdapter> = Arc::new(KeyedRoutes {
            log: Arc::clone(&log),
            physical: Arc::clone(&physical),
            delete_outcomes: Arc::clone(&delete_outcomes),
        });
        let probe: Arc<dyn InterfaceProbe> = Arc::new(FakeProbe(Arc::new(AtomicBool::new(true))));
        let tunnel = Arc::new(Tunnel::with_resolver(
            routes,
            probe,
            Arc::new(move |links| {
                inputs_cb.lock().unwrap().push(links.to_vec());
                let current = Arc::clone(&resolver_slot.lock().unwrap());
                current(links)
            }),
        ));
        let config = AppConfig {
            tunnel: TunnelSettings {
                interface_name: Some(TUN.into()),
                ..TunnelSettings::default()
            },
            ..Default::default()
        };
        let env = proxy_service::strategy::StrategyEnv::new(&config, dir.path().to_path_buf());
        Self {
            _dir: dir,
            env,
            tunnel,
            log,
            physical,
            resolved,
            resolver,
            resolver_inputs,
            delete_outcomes,
        }
    }

    fn set_resolver(&self, next: ResolverFn) {
        *self.resolver.lock().unwrap() = next;
    }

    fn calls(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn resolver_inputs(&self) -> Vec<Vec<String>> {
        self.resolver_inputs.lock().unwrap().clone()
    }

    fn rebind(
        &self,
        next_iface: &str,
        next_ips: Vec<std::net::IpAddr>,
    ) -> Result<proxy_service::strategy::ConnectProgress, proxy_service::strategy::ConnectError>
    {
        use proxy_service::strategy::ConnectionStrategy;

        self.log.lock().unwrap().clear();
        *self.physical.lock().unwrap() = next_iface.to_string();
        *self.resolved.lock().unwrap() = next_ips;
        self.tunnel.disconnect(&self.env, None).expect("disconnect");
        self.tunnel.commit_physical(&PhysicalRoute {
            interface: next_iface.to_string(),
            gateway_v4: Some(std::net::Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        });
        self.tunnel.connect(&self.env)
    }

    fn start_blocked_rebind(
        &self,
        blocked_ips: Vec<std::net::IpAddr>,
    ) -> (
        ConnectResult,
        std::thread::JoinHandle<ConnectResult>,
        std::sync::mpsc::Sender<()>,
    ) {
        use proxy_service::strategy::ConnectionStrategy;

        self.tunnel
            .prepare(&self.env, &[DOMAIN_LINK.to_string()])
            .expect("prepare");
        let initial = self.tunnel.connect(&self.env);
        self.tunnel.disconnect(&self.env, None).expect("disconnect");
        *self.physical.lock().unwrap() = "en1".into();
        self.tunnel.commit_physical(&PhysicalRoute {
            interface: "en1".to_string(),
            gateway_v4: Some(std::net::Ipv4Addr::new(192, 168, 1, 1)),
            gateway_v6: None,
        });

        let (entered_tx, entered_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel();
        let release_rx = Mutex::new(release_rx);
        self.set_resolver(Arc::new(move |_links| {
            entered_tx.send(()).expect("signal resolver entry");
            release_rx
                .lock()
                .unwrap()
                .recv_timeout(Duration::from_secs(5))
                .expect("release resolver");
            blocked_ips.clone()
        }));

        let tunnel_connect = Arc::clone(&self.tunnel);
        let env_connect = self.env.clone();
        let connect_thread = std::thread::spawn(move || tunnel_connect.connect(&env_connect));
        entered_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("rebind entered resolver");
        (initial, connect_thread, release_tx)
    }
}

fn route_call_destinations<'a>(calls: &'a [String], prefix: &str) -> Vec<&'a str> {
    calls
        .iter()
        .filter_map(|call| call.strip_prefix(prefix))
        .collect()
}

struct DriftOutcome {
    harness: DirectTunnelHarness,
    result: Result<proxy_service::strategy::ConnectProgress, proxy_service::strategy::ConnectError>,
    calls: Vec<String>,
    status: Option<proxy_core::state::status::TunnelStatus>,
}

fn connect_after_uplink_switch(next_iface: &str) -> DriftOutcome {
    use proxy_service::strategy::ConnectionStrategy;

    let harness = DirectTunnelHarness::new(vec![SERVER_IP.parse().unwrap()]);
    harness
        .tunnel
        .prepare(&harness.env, &[LINK.to_string()])
        .expect("prepare on en0");
    *harness.physical.lock().unwrap() = next_iface.into();
    let result = harness.tunnel.connect(&harness.env);
    let calls = harness.calls();
    let status = harness.tunnel.status();
    DriftOutcome {
        harness,
        result,
        calls,
        status,
    }
}

#[test]
fn connect_rolls_back_in_reverse_order_when_uplink_drifts_between_prepare_and_connect() {
    let outcome = connect_after_uplink_switch("en5");
    let added = route_call_destinations(&outcome.calls, "routes:add:");
    let deleted = route_call_destinations(&outcome.calls, "routes:delete:");
    let expected_reverse: Vec<&str> = added.iter().copied().rev().collect();
    let error = outcome
        .result
        .unwrap_err()
        .into_failed()
        .expect("Failed error");

    assert_eq!(error.kind, IpcErrorKind::OsAdapter);
    assert_eq!(error.code, "tunnel.uplink_changed");
    assert_eq!(error.debug_context, None);
    assert!(!outcome.harness.env.tunnel_snapshot_path().exists());
    assert!(outcome.status.is_none());
    assert_eq!(
        added,
        vec![
            "192.0.2.10/32",
            "0.0.0.0/1",
            "128.0.0.0/1",
            "::/1",
            "8000::/1"
        ]
    );
    assert_eq!(deleted, expected_reverse);
}

#[test]
fn connect_drift_with_failed_rollback_preserves_causes_and_only_leftover_in_snapshot() {
    use proxy_service::strategy::ConnectionStrategy;

    let h = DirectTunnelHarness::new(vec![SERVER_IP.parse().unwrap()]);
    h.tunnel
        .prepare(&h.env, &[LINK.to_string()])
        .expect("prepare on en0");
    *h.physical.lock().unwrap() = "en5".into();
    h.delete_outcomes.lock().unwrap().insert(
        "0.0.0.0/1".into(),
        Err(OsProxyError::OperationFailed(
            "simulated delete failure for 0.0.0.0/1".into(),
        )),
    );

    let drift_result = h.tunnel.connect(&h.env);
    let leftover_snapshot = proxy_os::load_tunnel_snapshot(&h.env.tunnel_snapshot_path())
        .expect("load snapshot")
        .expect("snapshot retained for leftover");

    h.log.lock().unwrap().clear();
    h.delete_outcomes.lock().unwrap().clear();
    let retry_result = h.tunnel.disconnect(&h.env, None);
    let retry_calls = h.calls();

    let error = drift_result
        .unwrap_err()
        .into_failed()
        .expect("Failed error");
    let debug = error
        .debug_context
        .expect("debug context preserves both causes");
    assert_eq!(error.kind, IpcErrorKind::OsAdapter);
    assert_eq!(error.code, "tunnel.uplink_changed");
    assert!(debug.contains("en0") && debug.contains("en5"), "{debug}");
    assert!(debug.contains("rollback failed"), "{debug}");
    assert!(debug.contains("0.0.0.0/1"), "{debug}");
    assert_eq!(
        leftover_snapshot
            .added_routes
            .iter()
            .map(|entry| entry.destination.to_string())
            .collect::<Vec<_>>(),
        vec!["0.0.0.0/1"]
    );
    assert!(retry_result.is_ok(), "{retry_result:?}");
    assert_eq!(
        route_call_destinations(&retry_calls, "routes:delete:"),
        vec!["0.0.0.0/1"]
    );
    assert!(!h.env.tunnel_snapshot_path().exists());
}

#[cfg(not(windows))]
#[test]
fn connect_treats_case_only_interface_change_as_drift_on_unix() {
    let outcome = connect_after_uplink_switch("EN0");
    let added = route_call_destinations(&outcome.calls, "routes:add:");
    let deleted = route_call_destinations(&outcome.calls, "routes:delete:");
    let error = outcome
        .result
        .unwrap_err()
        .into_failed()
        .expect("Failed error");

    assert_eq!(error.kind, IpcErrorKind::OsAdapter);
    assert_eq!(error.code, "tunnel.uplink_changed");
    assert_eq!(deleted, added.into_iter().rev().collect::<Vec<_>>());
    assert!(!outcome.harness.env.tunnel_snapshot_path().exists());
    assert!(outcome.status.is_none());
}

#[cfg(windows)]
#[test]
fn connect_accepts_case_only_interface_change_on_windows() {
    use proxy_service::strategy::ConnectProgress;

    let outcome = connect_after_uplink_switch("EN0");

    assert_eq!(outcome.result, Ok(ConnectProgress::Ready));
    assert!(route_call_destinations(&outcome.calls, "routes:delete:").is_empty());
}

#[test]
fn rebind_refreshes_server_ips_then_retains_refreshed_ips_when_next_resolution_is_empty() {
    use proxy_service::strategy::{ConnectProgress, ConnectionStrategy};

    let h = DirectTunnelHarness::new(vec!["192.0.2.10".parse().unwrap()]);
    h.tunnel
        .prepare(&h.env, &[DOMAIN_LINK.to_string()])
        .expect("prepare");
    let initial = h.tunnel.connect(&h.env);

    let first_rebind = h.rebind("en1", vec!["198.51.100.20".parse().unwrap()]);
    let first_rebind_calls = h.calls();

    let second_rebind = h.rebind("en2", Vec::new());
    let second_rebind_calls = h.calls();

    assert_eq!(initial, Ok(ConnectProgress::Ready));
    assert_eq!(first_rebind, Ok(ConnectProgress::Ready));
    assert_eq!(second_rebind, Ok(ConnectProgress::Ready));
    assert_eq!(
        h.resolver_inputs(),
        vec![
            vec![DOMAIN_LINK.to_string()],
            vec![DOMAIN_LINK.to_string()],
            vec![DOMAIN_LINK.to_string()],
        ]
    );
    assert_eq!(
        route_call_destinations(&first_rebind_calls, "routes:add:"),
        vec![
            "198.51.100.20/32",
            "0.0.0.0/1",
            "128.0.0.0/1",
            "::/1",
            "8000::/1",
        ]
    );
    assert_eq!(
        route_call_destinations(&second_rebind_calls, "routes:add:"),
        vec![
            "198.51.100.20/32",
            "0.0.0.0/1",
            "128.0.0.0/1",
            "::/1",
            "8000::/1",
        ]
    );
}

#[test]
fn rebind_shutdown_while_resolving_allows_blocking_disconnect_and_skips_os_mutations() {
    use proxy_service::strategy::{ConnectError, ConnectProgress, ConnectionStrategy};

    let h = DirectTunnelHarness::new(vec!["192.0.2.10".parse().unwrap()]);
    let (initial, connect_thread, release_tx) =
        h.start_blocked_rebind(vec!["198.51.100.20".parse().unwrap()]);
    h.tunnel.begin_shutdown();

    // Blocking disconnect (`wait = None`) must complete BEFORE the resolver is released,
    // proving `self.gate` is not held during synchronous DNS resolution.
    let (disc_tx, disc_rx) = std::sync::mpsc::channel();
    let tunnel_disc = Arc::clone(&h.tunnel);
    let env_disc = h.env.clone();
    let disc_thread = std::thread::spawn(move || {
        let result = tunnel_disc.disconnect(&env_disc, None);
        disc_tx.send(result).expect("send disconnect result");
    });
    let shutdown_disconnect = disc_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("blocking disconnect completed while resolver was blocked");
    disc_thread.join().expect("disconnect thread panicked");

    h.log.lock().unwrap().clear();
    release_tx.send(()).expect("unblock resolver");
    let rebind_result = connect_thread.join().expect("connect thread panicked");
    let post_shutdown_calls = h.calls();

    assert_eq!(initial, Ok(ConnectProgress::Ready));
    assert!(shutdown_disconnect.is_ok(), "{shutdown_disconnect:?}");
    assert_eq!(rebind_result, Err(ConnectError::Cancelled));
    assert!(
        post_shutdown_calls.is_empty(),
        "expected zero OS mutations after shutdown, got {post_shutdown_calls:?}"
    );
    assert_eq!(
        h.resolver_inputs(),
        vec![vec![DOMAIN_LINK.to_string()], vec![DOMAIN_LINK.to_string()]]
    );
}

#[test]
fn rebind_session_replacement_while_resolving_cancels_stale_connect_without_writes() {
    use proxy_service::strategy::{ConnectError, ConnectProgress, ConnectionStrategy};

    let h = DirectTunnelHarness::new(vec!["192.0.2.10".parse().unwrap()]);
    let (initial, stale_thread, release_tx) =
        h.start_blocked_rebind(vec!["198.51.100.20".parse().unwrap()]);

    // Replace the session WITHOUT shutdown while the old rebind is still resolving.
    h.set_resolver(Arc::new(|_links| vec!["203.0.113.77".parse().unwrap()]));
    let replacement_prepare = h.tunnel.prepare(&h.env, &[REPLACEMENT_LINK.to_string()]);
    h.log.lock().unwrap().clear();

    release_tx.send(()).expect("unblock stale resolver");
    let stale_result = stale_thread.join().expect("stale connect thread panicked");
    let stale_calls = h.calls();

    let replacement_connect = h.tunnel.connect(&h.env);
    let replacement_calls = h.calls();

    assert_eq!(initial, Ok(ConnectProgress::Ready));
    assert!(replacement_prepare.is_ok(), "{replacement_prepare:?}");
    assert_eq!(stale_result, Err(ConnectError::Cancelled));
    assert!(
        stale_calls.is_empty(),
        "expected zero stale OS mutations, got {stale_calls:?}"
    );
    assert_eq!(replacement_connect, Ok(ConnectProgress::Ready));
    assert_eq!(
        route_call_destinations(&replacement_calls, "routes:add:"),
        vec![
            "203.0.113.77/32",
            "0.0.0.0/1",
            "128.0.0.0/1",
            "::/1",
            "8000::/1",
        ]
    );
    assert_eq!(
        h.resolver_inputs(),
        vec![
            vec![DOMAIN_LINK.to_string()],
            vec![DOMAIN_LINK.to_string()],
            vec![REPLACEMENT_LINK.to_string()],
        ]
    );
}
