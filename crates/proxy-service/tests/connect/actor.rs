//! Actor wiring: tuning guard, overlay baked into the session config, collapse re-probe.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proxy_core::xray::connect::{
    ConnectMethodSource, ConnectMethodStatus, ConnectOverlay, PlanScope,
};
use proxy_core::xray::tuning::TransportTuningProfile;
use proxy_core::{
    AppConfig, IpcCommand, IpcErrorKind, IpcResponse, ProxyError, SubscriptionSource,
};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::connect::{CarouselDriver, DriverRequest, Resolution, ResolvePath};
use proxy_service::ipc::handler::handle_command;
use proxy_service::runtime::supervisor::SupervisorConfig;
use proxy_service::state::InnerState;
use tokio::net::TcpListener;

const VLESS: &str =
    "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

/// Counts `enable()` calls: a re-probe swap must not re-apply the OS proxy.
struct QuietAdapter {
    enables: Arc<AtomicUsize>,
}

impl SystemProxyAdapter for QuietAdapter {
    fn enable(&self, _: &str, _: u16, _: &[String]) -> Result<(), OsProxyError> {
        self.enables.fetch_add(1, Ordering::SeqCst);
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
    fn restore(&self, _: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }
    fn restore_and_forget(&self, _: &ProxySnapshot) -> Result<(), OsProxyError> {
        Ok(())
    }
    fn disable_owned(&self, _: &str, _: u16) -> Result<(), OsProxyError> {
        Ok(())
    }
}

/// What one `resolve` call does; call `n` plays `script[min(n, len - 1)]`.
#[derive(Clone, Copy)]
pub(crate) enum Step {
    Win(ConnectOverlay),
    /// Every candidate failed: profile verbatim + typed exhausted warning.
    Exhausted,
    /// Never answers (a stuck probe); the future's drop is recorded.
    Hang,
}

/// Sets the flag when the resolve future is dropped (cancelled).
struct DropFlag(Arc<AtomicBool>);

impl Drop for DropFlag {
    fn drop(&mut self) {
        self.0.store(true, Ordering::SeqCst);
    }
}

/// Records every request's `force_full` and plays its script.
pub(crate) struct FakeDriver {
    pub(crate) seen: Mutex<Vec<bool>>,
    pub(crate) scopes: Mutex<Vec<PlanScope>>,
    script: Vec<Step>,
    pub(crate) dropped: Arc<AtomicBool>,
}

impl CarouselDriver for FakeDriver {
    fn resolve(
        &self,
        request: DriverRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Resolution> + Send>> {
        let mut seen = self.seen.lock().expect("seen");
        let step = self.script[seen.len().min(self.script.len() - 1)];
        seen.push(request.force_full);
        self.scopes.lock().expect("scopes").push(request.scope);
        let guard = DropFlag(Arc::clone(&self.dropped));
        Box::pin(async move {
            let _guard = guard;
            match step {
                Step::Win(overlay) => Resolution {
                    overlay,
                    path: ResolvePath::Full,
                    warning: None,
                    last_good_failed: false,
                },
                Step::Exhausted => Resolution::verbatim(
                    ResolvePath::Exhausted,
                    Some(ProxyError::new(
                        IpcErrorKind::ConnectProbeExhausted,
                        "connect.probe_exhausted",
                        "every candidate failed",
                    )),
                ),
                Step::Hang => std::future::pending().await,
            }
        })
    }
}

pub(crate) fn frag() -> ConnectOverlay {
    ConnectOverlay {
        hello_fragment: true,
        ..Default::default()
    }
}

pub(crate) fn keepalive() -> ConnectOverlay {
    ConnectOverlay {
        tcp_keepalive: true,
        ..Default::default()
    }
}

pub(crate) struct Harness {
    _dir: tempfile::TempDir,
    _inbound: TcpListener,
    pub(crate) handle: ServiceHandle,
    pub(crate) driver: Arc<FakeDriver>,
    config_path: std::path::PathBuf,
    /// One line per engine start (the mock xray appends it).
    start_log: std::path::PathBuf,
    pub(crate) enables: Arc<AtomicUsize>,
    pub(crate) local_port: u16,
}

pub(crate) async fn harness(profile: TransportTuningProfile) -> Harness {
    harness_with(profile, vec![Step::Win(frag())], None).await
}

pub(crate) async fn harness_with(
    profile: TransportTuningProfile,
    script: Vec<Step>,
    deadline: Option<Duration>,
) -> Harness {
    let inbound = crate::support::reserve_inbound().await;
    let port = inbound.local_addr().expect("addr").port();
    let dir = tempfile::tempdir().expect("dir");
    let start_log = dir.path().join("xray-starts.log");
    let xray = dir.path().join("counting-xray.sh");
    std::fs::write(
        &xray,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"version\" ]; then echo \"Xray 25.1.1 (Mock)\"; exit 0; fi\n\
             if [ \"$1\" = \"run\" ] && [ \"$2\" = \"-test\" ]; then exit 0; fi\n\
             if [ \"$1\" = \"run\" ]; then echo start >> '{}'; sleep 60; fi\n",
            start_log.display()
        ),
    )
    .expect("write mock xray");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&xray, std::fs::Permissions::from_mode(0o755))
            .expect("chmod mock xray");
    }
    let config_path = dir.path().join("xray-config.json");
    let mut config = AppConfig {
        local_port: port,
        xray_config_path: Some(config_path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    config.transport_tuning.profile = profile;
    let engine = crate::support::engine(xray, &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.path().join("config.toml"),
        engine,
        dir.path().join("state"),
    );
    inner.set_egress_gate(std::sync::Arc::new(crate::support::PassingEgress));
    let enables = Arc::new(AtomicUsize::new(0));
    inner.set_adapter(Arc::new(QuietAdapter {
        enables: Arc::clone(&enables),
    }));
    let driver = Arc::new(FakeDriver {
        seen: Mutex::new(Vec::new()),
        scopes: Mutex::new(Vec::new()),
        script,
        dropped: Arc::new(AtomicBool::new(false)),
    });
    inner.set_carousel_driver(driver.clone());
    if let Some(deadline) = deadline {
        inner.set_connect_resolve_deadline(deadline);
    }
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    Harness {
        _dir: dir,
        _inbound: inbound,
        handle,
        driver,
        config_path,
        start_log,
        enables,
        local_port: port,
    }
}

impl Harness {
    /// How many times the session engine was started.
    pub(crate) fn engine_starts(&self) -> usize {
        std::fs::read_to_string(&self.start_log)
            .map(|raw| raw.lines().count())
            .unwrap_or(0)
    }

    /// Waits for exactly `count` engine starts, then checks no further start follows.
    pub(crate) async fn expect_starts(&self, count: usize) {
        if count > 0 {
            assert!(
                wait_for(|| self.engine_starts() >= count).await,
                "expected {count} engine starts, saw {}",
                self.engine_starts()
            );
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(self.engine_starts(), count, "engine start count");
    }

    pub(crate) fn config_text(&self) -> String {
        std::fs::read_to_string(&self.config_path).unwrap_or_default()
    }

    /// The typed condition parked next to the session (`state.last_error`).
    pub(crate) async fn last_error_code(&self) -> Option<String> {
        self.handle
            .with_state(|state| state.last_error.as_ref().map(|error| error.code.clone()))
            .await
    }
}

pub(crate) async fn install(h: &Harness) {
    let install = call(
        &h.handle,
        IpcCommand::InstallSubscription {
            source: SubscriptionSource::Inline { body: VLESS.into() },
        },
    )
    .await;
    assert!(
        matches!(install.last(), Some(IpcResponse::Subscription { .. })),
        "{install:?}"
    );
}

pub(crate) async fn call(handle: &ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
    handle_command(handle.clone(), command, &PeerIdentity::privileged_test()).await
}

async fn connect(h: &Harness) {
    install(h).await;
    let enable = call(&h.handle, IpcCommand::EnableProxy).await;
    assert!(matches!(enable.last(), Some(IpcResponse::Ok)), "{enable:?}");
}

fn config_has_fragment(h: &Harness) -> bool {
    h.config_text().contains("\"tlshello\"")
}

pub(crate) async fn wait_for(mut check: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    false
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r1_connect_bakes_the_winner_into_the_session_config_and_reports_it() {
    let h = harness(TransportTuningProfile::Off).await;
    connect(&h).await;

    assert_eq!(h.driver.seen.lock().expect("seen").as_slice(), &[false]);
    assert!(
        config_has_fragment(&h),
        "winner overlay is in the xray config"
    );
    let status = h.handle.status().connect_method.expect("connect_method");
    assert_eq!(status.source, ConnectMethodSource::Overlay);
    assert!(!status.probing);
    assert!(status.last_probe_unix.is_some());
    assert_eq!(status.error_kind, None, "proof obtained -> no error kind");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r4_user_tuning_profile_still_runs_a_fingerprint_only_carousel() {
    let h = harness(TransportTuningProfile::Conservative).await;
    connect(&h).await;

    assert_eq!(
        h.driver.scopes.lock().expect("scopes").as_slice(),
        &[PlanScope::FingerprintOnly],
        "the egress must stay recoverable under a tuning profile"
    );
    assert!(!config_has_fragment(&h), "transport knobs stay user-owned");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r5_forced_collapse_reprobes_and_the_cooldown_holds() {
    let h = harness(TransportTuningProfile::Off).await;
    connect(&h).await;
    assert_eq!(h.driver.seen.lock().expect("seen").len(), 1);

    h.handle.inject_quality_collapse().await;
    let reprobed = wait_for(|| h.driver.seen.lock().expect("seen").len() == 2).await;
    assert!(reprobed, "collapse triggers a re-probe");
    assert_eq!(
        h.driver.seen.lock().expect("seen").as_slice(),
        &[false, true]
    );
    assert!(
        wait_for(|| h.handle.status().engine.listening).await,
        "session is re-established after the controlled reconnect"
    );

    // Inside the 5 minute cooldown: ignored, session untouched.
    h.handle.inject_quality_collapse().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(h.driver.seen.lock().expect("seen").len(), 2);
    assert!(h.handle.status().engine.listening);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn collapse_is_ignored_when_the_carousel_is_disabled() {
    let h = harness(TransportTuningProfile::Conservative).await;
    connect(&h).await;
    h.handle.inject_quality_collapse().await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(
        h.driver.seen.lock().expect("seen").len(),
        1,
        "only the connect-time fingerprint probe; no collapse re-probe under a tuning profile"
    );
    assert!(h.handle.status().engine.listening);
}

fn inbound_ports(config: &str) -> Vec<u64> {
    let json: serde_json::Value = serde_json::from_str(config).expect("xray config json");
    json["inbounds"]
        .as_array()
        .map(|list| list.iter().filter_map(|i| i["port"].as_u64()).collect())
        .unwrap_or_default()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn r4_reprobe_winner_swaps_only_the_engine_on_the_same_port() {
    let h = harness_with(
        TransportTuningProfile::Off,
        vec![Step::Win(frag()), Step::Win(keepalive())],
        None,
    )
    .await;
    connect(&h).await;
    let before = h.config_text();
    assert!(before.contains("\"tlshello\"") && !before.contains("tcpKeepAliveIdle"));
    h.expect_starts(1).await;
    assert_eq!(h.enables.load(Ordering::SeqCst), 1);
    let first_probe = h
        .handle
        .status()
        .connect_method
        .and_then(|m| m.last_probe_unix);

    h.handle.inject_quality_collapse().await;
    assert!(
        wait_for(|| h.engine_starts() == 2 && h.handle.status().engine.listening).await,
        "engine restarted with the winner"
    );

    let after = h.config_text();
    assert!(
        after.contains("tcpKeepAliveIdle") && !after.contains("\"tlshello\""),
        "engine config now carries the second overlay"
    );
    assert!(
        inbound_ports(&before).contains(&u64::from(h.local_port))
            && inbound_ports(&after).contains(&u64::from(h.local_port)),
        "same local port before and after"
    );
    assert_eq!(
        h.enables.load(Ordering::SeqCst),
        1,
        "OS proxy adapter is not re-applied by an engine swap"
    );
    let status = h.handle.status();
    assert!(status.proxy.enabled, "still connected");
    assert_eq!(
        status.connect_method.map(|m| m.source),
        Some(ConnectMethodSource::Overlay)
    );
    assert!(status.connect_method.and_then(|m| m.last_probe_unix) >= first_probe);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_reprobe_keeps_the_session_and_the_running_method_status() {
    let h = harness_with(
        TransportTuningProfile::Off,
        vec![Step::Win(frag()), Step::Exhausted],
        None,
    )
    .await;
    connect(&h).await;
    let running = h.handle.status().connect_method.expect("method");
    assert_eq!(running.source, ConnectMethodSource::Overlay);

    h.handle.inject_quality_collapse().await;
    assert_eq!(h.driver.seen.lock().expect("seen").len(), 2);

    let after = h.handle.status();
    let after_method = after.connect_method.expect("method");
    assert_eq!(
        after_method,
        ConnectMethodStatus {
            error_kind: Some(IpcErrorKind::ConnectProbeExhausted),
            ..running
        },
        "status still describes the overlay that is running, plus the typed failure"
    );
    assert_eq!(after_method.source, ConnectMethodSource::Overlay);
    assert!(!after_method.probing);
    assert!(
        after.engine.listening && after.proxy.enabled,
        "session kept"
    );
    h.expect_starts(1).await;
    assert!(h.config_text().contains("\"tlshello\""));
    assert_eq!(
        h.last_error_code().await.as_deref(),
        Some("connect.probe_exhausted")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_clears_the_connect_method_status() {
    let h = harness(TransportTuningProfile::Off).await;
    connect(&h).await;
    assert!(h.handle.status().connect_method.is_some());
    let off = call(&h.handle, IpcCommand::Disconnect).await;
    assert!(matches!(off.last(), Some(IpcResponse::Ok)), "{off:?}");
    assert_eq!(h.handle.status().connect_method, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fourth_collapse_reports_reprobe_exhausted_and_never_reconnects() {
    let h = harness(TransportTuningProfile::Off).await;
    connect(&h).await;
    for _ in 0..3 {
        h.handle.inject_quality_collapse_after_cooldown().await;
    }
    // One connect probe + three re-probes.
    assert_eq!(h.driver.seen.lock().expect("seen").len(), 4);
    assert_eq!(h.last_error_code().await, None);

    h.handle.inject_quality_collapse_after_cooldown().await;
    assert_eq!(
        h.driver.seen.lock().expect("seen").len(),
        4,
        "no fourth re-probe"
    );
    assert_eq!(
        h.last_error_code().await.as_deref(),
        Some("connect.reprobe_exhausted")
    );
    let status = h.handle.status();
    assert!(
        status.engine.listening && status.proxy.enabled,
        "session kept"
    );
    assert_eq!(
        status.connect_method.expect("method").error_kind,
        Some(IpcErrorKind::ConnectProbeExhausted),
        "reprobe exhaustion is typed in the method status"
    );
    h.expect_starts(1).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn all_fail_connect_reports_exhausted_error_kind_on_a_verbatim_session() {
    let h = harness_with(TransportTuningProfile::Off, vec![Step::Exhausted], None).await;
    connect(&h).await;
    let method = h.handle.status().connect_method.expect("method");
    assert_eq!(method.source, ConnectMethodSource::Profile);
    assert_eq!(method.error_kind, Some(IpcErrorKind::ConnectProbeExhausted));
}
