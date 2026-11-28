use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use proxy_core::xray::connect::ConnectOverlay;
use proxy_core::{
    AppConfig, IpcCommand, IpcErrorKind, IpcResponse, ProxyError, SubscriptionSource,
};
use proxy_ipc::PeerIdentity;
use proxy_os::error::OsProxyError;
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::model::snapshot::{ProxyEndpointSnapshot, ProxySnapshot};
use proxy_service::actor::{self, ServiceHandle};
use proxy_service::connect::{
    CarouselDriver, DriverRequest, EgressGate, EgressOutcome, Resolution, ResolvePath,
};
use proxy_service::ipc::handler::handle_command;
use proxy_service::runtime::supervisor::SupervisorConfig;
use proxy_service::state::InnerState;
use tokio::net::TcpListener;

const VLESS: &str =
    "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc&sni=example.com&fp=chrome#test";

/// A config the current builder could have written (one outbound, no balancer).
const CLEAN_CONFIG: &str = r#"{"outbounds":[{"tag":"proxy-xhttp-1","protocol":"freedom"}],
"routing":{"rules":[]}}"#;

/// A config from an older build: leastLoad balancer, one proxy outbound.
const STALE_CONFIG: &str = r#"{"outbounds":[{"tag":"proxy-old","protocol":"freedom"}],
"routing":{"balancers":[{"tag":"lb","selector":["proxy-"],"strategy":{"type":"leastLoad"}}],"rules":[]}}"#;

/// Counts OS mutations: the gate must keep `enable` from ever being called.
struct CountingAdapter {
    enables: Arc<AtomicUsize>,
}

impl SystemProxyAdapter for CountingAdapter {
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

/// The mock probe runner: answers a fixed verdict and counts its calls.
struct FakeGate {
    passes: bool,
    calls: Arc<AtomicUsize>,
}

impl EgressGate for FakeGate {
    fn check(&self, _port: u16) -> Pin<Box<dyn Future<Output = EgressOutcome> + Send>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let passes = self.passes;
        Box::pin(async move {
            if passes {
                EgressOutcome::pass()
            } else {
                EgressOutcome::fail(vec!["cand=0 t0=err:ReadTimeout:-:6000ms:0B".to_owned()])
            }
        })
    }
}

/// A gate whose probe never finishes: only a Disconnect can end the Enable.
struct HangingGate {
    calls: Arc<AtomicUsize>,
}

impl EgressGate for HangingGate {
    fn check(&self, _port: u16) -> Pin<Box<dyn Future<Output = EgressOutcome> + Send>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::pending())
    }
}

/// Carousel stand-in: either a PASS or every candidate failed.
struct FakeDriver {
    pass: bool,
}

impl CarouselDriver for FakeDriver {
    fn resolve(&self, _: DriverRequest) -> Pin<Box<dyn Future<Output = Resolution> + Send>> {
        let pass = self.pass;
        Box::pin(async move {
            if pass {
                Resolution {
                    overlay: ConnectOverlay::default(),
                    path: ResolvePath::Full,
                    warning: None,
                    last_good_failed: false,
                }
            } else {
                Resolution::verbatim(
                    ResolvePath::Exhausted,
                    Some(ProxyError::new(
                        IpcErrorKind::ConnectProbeExhausted,
                        "connect.probe_exhausted",
                        "every candidate failed",
                    )),
                )
            }
        })
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    _inbound: TcpListener,
    handle: ServiceHandle,
    config_path: std::path::PathBuf,
    /// Created by the mock xray when it is started for real (not `run -test`).
    spawned_marker: std::path::PathBuf,
    enables: Arc<AtomicUsize>,
    gate_calls: Arc<AtomicUsize>,
}

struct Setup {
    carousel: bool,
    carousel_passes: bool,
    gate_passes: bool,
    gate_hangs: bool,
}

async fn harness(setup: Setup) -> Harness {
    let inbound = crate::support::reserve_inbound().await;
    let port = inbound.local_addr().expect("addr").port();
    let dir = tempfile::tempdir().expect("dir");
    let xray = dir.path().join("mock-xray.sh");
    std::fs::write(
        &xray,
        "#!/bin/sh\nif [ \"$1\" = \"version\" ]; then echo \"Xray 25.1.1 (Mock)\"; exit 0; fi\n\
         if [ \"$1\" = \"run\" ] && [ \"$2\" = \"-test\" ]; then exit 0; fi\n\
         if [ \"$1\" = \"run\" ]; then touch \"$0.spawned\"; sleep 60; fi\n",
    )
    .expect("write mock xray");
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&xray, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    }
    let config_path = dir.path().join("xray-config.json");
    let spawned_marker = dir.path().join("mock-xray.sh.spawned");
    let mut config = AppConfig {
        local_port: port,
        xray_config_path: Some(config_path.to_string_lossy().into_owned()),
        ..Default::default()
    };
    if !setup.carousel {
        config.transport_tuning.profile =
            proxy_core::xray::tuning::TransportTuningProfile::Conservative;
    }
    let engine = crate::support::engine(xray, &config);
    let mut inner = InnerState::with_paths(
        config,
        dir.path().join("config.toml"),
        engine,
        dir.path().join("state"),
    );
    let enables = Arc::new(AtomicUsize::new(0));
    inner.set_adapter(Arc::new(CountingAdapter {
        enables: Arc::clone(&enables),
    }));
    inner.set_carousel_driver(Arc::new(FakeDriver {
        pass: setup.carousel_passes,
    }));
    let gate_calls = Arc::new(AtomicUsize::new(0));
    if setup.gate_hangs {
        inner.set_egress_gate(Arc::new(HangingGate {
            calls: Arc::clone(&gate_calls),
        }));
    } else {
        inner.set_egress_gate(Arc::new(FakeGate {
            passes: setup.gate_passes,
            calls: Arc::clone(&gate_calls),
        }));
    }
    let handle = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;
    Harness {
        _dir: dir,
        _inbound: inbound,
        handle,
        config_path,
        spawned_marker,
        enables,
        gate_calls,
    }
}

async fn call(handle: &ServiceHandle, command: IpcCommand) -> Vec<IpcResponse> {
    handle_command(handle.clone(), command, &PeerIdentity::privileged_test()).await
}

async fn install(h: &Harness) {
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

async fn enable(h: &Harness) -> Option<IpcResponse> {
    call(&h.handle, IpcCommand::EnableProxy).await.pop()
}

fn setup(carousel: bool, carousel_passes: bool, gate_passes: bool) -> Setup {
    Setup {
        carousel,
        carousel_passes,
        gate_passes,
        gate_hangs: false,
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stale_balancer_config_is_replaced_even_with_the_carousel_off() {
    let h = harness(setup(false, false, true)).await;
    install(&h).await;
    std::fs::write(&h.config_path, STALE_CONFIG).expect("stale config");

    assert!(matches!(enable(&h).await, Some(IpcResponse::Ok)));

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&h.config_path).expect("config"))
            .expect("json");
    assert!(
        written.pointer("/routing/balancers").is_none(),
        "single-outbound routing has no balancer: {written}"
    );
    let tags: Vec<&str> = written["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .filter_map(|o| o["tag"].as_str())
        .filter(|t| t.starts_with("proxy-"))
        .collect();
    assert_eq!(tags.len(), 1, "exactly one proxy outbound: {tags:?}");
    assert_ne!(tags[0], "proxy-old", "the stale outbound is gone");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_cache_a_healthy_disk_config_is_reused_untouched() {
    let h = harness(setup(true, false, true)).await;
    std::fs::write(&h.config_path, CLEAN_CONFIG).expect("clean config");

    assert!(matches!(enable(&h).await, Some(IpcResponse::Ok)));

    assert_eq!(
        std::fs::read_to_string(&h.config_path).expect("config"),
        CLEAN_CONFIG
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_cache_a_stale_disk_config_fails_typed_and_never_starts_xray() {
    let h = harness(setup(true, false, true)).await;
    std::fs::write(&h.config_path, STALE_CONFIG).expect("stale config");

    let Some(IpcResponse::Error { error, .. }) = enable(&h).await else {
        panic!("Enable must refuse a stale disk config with no links");
    };
    assert_eq!(error.kind, IpcErrorKind::StaleXrayConfig);
    assert_eq!(error.code, "engine.stale_xray_config");

    assert!(!h.spawned_marker.exists(), "xray was never spawned");
    assert_eq!(h.enables.load(Ordering::SeqCst), 0, "OS proxy untouched");
    assert_eq!(h.gate_calls.load(Ordering::SeqCst), 0);
    let status = h.handle.status();
    assert!(!status.engine.running);
    assert!(!status.proxy.enabled);
    assert_eq!(
        std::fs::read_to_string(&h.config_path).expect("config"),
        STALE_CONFIG,
        "stale file left untouched"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn dead_outbound_fails_enable_typed_and_never_touches_the_os_proxy() {
    let h = harness(setup(true, false, false)).await;
    install(&h).await;

    let Some(IpcResponse::Error { error, .. }) = enable(&h).await else {
        panic!("Enable must fail without proven egress");
    };
    assert_eq!(error.kind, IpcErrorKind::EgressUnreachable);
    assert_eq!(error.code, "connect.egress_unreachable");
    let detail = error.debug_context.as_deref().expect("summary detail");
    assert!(detail.contains("cand="), "{detail}");
    assert!(!detail.contains("://"), "{detail}");

    assert_eq!(
        h.enables.load(Ordering::SeqCst),
        0,
        "OS proxy never applied"
    );
    assert_eq!(h.gate_calls.load(Ordering::SeqCst), 1);
    let status = h.handle.status();
    assert!(!status.proxy.enabled);
    assert!(!status.engine.running, "engine stopped");
    assert_eq!(
        status.service.last_error_kind,
        Some(IpcErrorKind::EgressUnreachable)
    );
    assert!(status.service.last_error.is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn carousel_pass_in_the_same_enable_skips_the_gate() {
    let h = harness(setup(true, true, false)).await;
    install(&h).await;

    assert!(matches!(enable(&h).await, Some(IpcResponse::Ok)));

    assert_eq!(h.gate_calls.load(Ordering::SeqCst), 0, "no second probe");
    assert_eq!(h.enables.load(Ordering::SeqCst), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn passing_gate_leaves_the_success_path_unchanged() {
    let h = harness(setup(false, false, true)).await;
    install(&h).await;

    assert!(matches!(enable(&h).await, Some(IpcResponse::Ok)));

    assert_eq!(h.gate_calls.load(Ordering::SeqCst), 1);
    assert_eq!(h.enables.load(Ordering::SeqCst), 1);
    let status = h.handle.status();
    assert!(status.proxy.enabled);
    // The fingerprint-only carousel (tuning profile set) found no better
    // candidate (fake driver: exhausted); that probe warning is the only error.
    assert_eq!(
        status.service.last_error_kind,
        Some(IpcErrorKind::ConnectProbeExhausted)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disconnect_during_the_egress_gate_cancels_enable_cleanly() {
    let h = harness(Setup {
        gate_hangs: true,
        ..setup(false, false, true)
    })
    .await;
    install(&h).await;

    let handle = h.handle.clone();
    let pending = tokio::spawn(async move { call(&handle, IpcCommand::EnableProxy).await.pop() });
    while h.gate_calls.load(Ordering::SeqCst) == 0 {
        tokio::task::yield_now().await;
    }

    call(&h.handle, IpcCommand::Disconnect).await;

    let Some(IpcResponse::Error { error, .. }) = pending.await.expect("enable task") else {
        panic!("Enable must be cancelled by Disconnect");
    };
    assert_eq!(error.code, "engine.cancelled");
    assert_eq!(
        h.enables.load(Ordering::SeqCst),
        0,
        "OS proxy never applied"
    );
    let status = h.handle.status();
    assert!(!status.engine.running, "engine stopped after Disconnect");
    assert_eq!(status.service.last_error_kind, None);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn startup_regenerates_a_stale_disk_config_from_cached_links() {
    let h = harness(setup(true, false, true)).await;
    install(&h).await;
    std::fs::write(&h.config_path, STALE_CONFIG).expect("stale config");
    let dir = h._dir.path();

    // A fresh service process over the same state dir (cache survives, file is stale).
    let config = AppConfig {
        local_port: crate::support::free_port().await,
        xray_config_path: Some(h.config_path.to_string_lossy().into_owned()),
        subscription_source: Some(SubscriptionSource::Inline { body: VLESS.into() }),
        ..Default::default()
    };
    let engine = crate::support::engine(dir.join("mock-xray.sh"), &config);
    let inner = InnerState::with_paths(config, dir.join("config2.toml"), engine, dir.join("state"));
    let _restarted = actor::spawn_with_supervisor(inner, SupervisorConfig::test_fast()).await;

    let written: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&h.config_path).expect("config"))
            .expect("json");
    assert!(written.pointer("/routing/balancers").is_none(), "{written}");
    assert!(!h.spawned_marker.exists(), "no engine start at startup");
}
