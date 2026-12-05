use std::path::Path;
use std::sync::Mutex;

use proxy_core::xray::connect::{
    plan_candidates, CandidateResult, ConnectOverlay, OverlayStore, ProbeErrorKind, TargetResult,
    PROBE_TARGETS,
};
use proxy_core::{IpcErrorKind, ProxyError};
use proxy_probe::{ProbeEndpoint, ProbeLimits};
use proxy_service::connect::store_io;
use proxy_service::connect::{
    pick_profile_outbound, resolve_and_persist, ProbeLauncher, ProbeRunner, ResolvePath,
};
use serde_json::{json, Value};

pub fn reality_outbound() -> Value {
    json!({
        "tag": "proxy-reality-1",
        "protocol": "vless",
        "settings": { "vnext": [{
            "address": "node.invalid", "port": 443,
            "users": [{ "id": "11111111-2222-3333-4444-555555555555", "encryption": "none" }]
        }]},
        "streamSettings": {
            "network": "tcp",
            "security": "reality",
            "realitySettings": {
                "serverName": "front.invalid", "fingerprint": "chrome",
                "publicKey": "pbk", "shortId": "ab"
            }
        }
    })
}

#[derive(Default)]
pub struct MockLauncher {
    pub starts: usize,
    pub stops: usize,
    pub fail_start: bool,
    /// Fail only the first N starts (a stolen port), then succeed.
    pub fail_first: usize,
    pub config_seen: Vec<Value>,
    /// Error code of an injected failure; `None` = `connect.probe_core_spawn`.
    pub fail_code: Option<&'static str>,
}

impl ProbeLauncher for MockLauncher {
    async fn start(&mut self, config_path: &Path, _first_port: u16) -> Result<(), ProxyError> {
        self.starts += 1;
        let raw = std::fs::read_to_string(config_path).expect("probe config written before start");
        self.config_seen
            .push(serde_json::from_str(&raw).expect("probe config json"));
        if self.fail_start || self.starts <= self.fail_first {
            return Err(ProxyError::new(
                IpcErrorKind::Engine,
                self.fail_code.unwrap_or("connect.probe_core_spawn"),
                "no",
            ));
        }
        Ok(())
    }

    async fn stop(&mut self) {
        self.stops += 1;
    }
}

/// Passes exactly the candidate indexes `passing` returns true for.
pub struct FakeRunner<F: Fn(usize, &[ProbeEndpoint]) -> bool + Sync> {
    pub passes: F,
    pub calls: Mutex<Vec<Vec<u8>>>,
}

/// The verdict rechecks the bulk target's full length.
fn target_bytes(min_bytes: Option<u64>) -> u64 {
    min_bytes.unwrap_or(0)
}

fn result(index: u8, pass: bool) -> CandidateResult {
    let targets = PROBE_TARGETS
        .iter()
        .map(|t| TargetResult {
            url: t.url.to_string(),
            ok: pass,
            status: pass.then_some(200),
            bytes: if pass { target_bytes(t.min_bytes) } else { 0 },
            elapsed_ms: 1,
            transfer_ms: None,
            error_kind: (!pass).then_some(ProbeErrorKind::ReadTimeout),
        })
        .collect();
    CandidateResult { index, targets }
}

impl<F: Fn(usize, &[ProbeEndpoint]) -> bool + Sync> ProbeRunner for FakeRunner<F> {
    async fn run(&self, endpoints: &[ProbeEndpoint], _limits: ProbeLimits) -> Vec<CandidateResult> {
        let call = {
            let mut calls = self.calls.lock().expect("calls");
            calls.push(endpoints.iter().map(|e| e.index).collect());
            calls.len() - 1
        };
        endpoints
            .iter()
            .map(|e| result(e.index, (self.passes)(call, std::slice::from_ref(e))))
            .collect()
    }
}

fn runner<F: Fn(usize, &[ProbeEndpoint]) -> bool + Sync>(passes: F) -> FakeRunner<F> {
    FakeRunner {
        passes,
        calls: Mutex::new(Vec::new()),
    }
}

fn frag() -> ConnectOverlay {
    ConnectOverlay {
        hello_fragment: true,
        ..Default::default()
    }
}

async fn seed_last_good(dir: &Path, overlay: ConnectOverlay) {
    let identity =
        proxy_core::xray::connect::profile_identity(&reality_outbound()).expect("identity");
    let mut store = OverlayStore::default();
    store.upsert_ok(identity, overlay, 100);
    store_io::save(dir, &store).await.expect("seed");
}

#[tokio::test]
async fn r1_cold_connect_runs_the_carousel_and_persists_the_winner() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    let planned = plan_candidates(&outbound, None);
    assert_eq!(planned[1].overlay, frag(), "planner order assumption");

    let mut launcher = MockLauncher::default();
    // c0 (profile verbatim) cannot pass; c1 (fragment) can.
    let fake = runner(|_, eps| eps[0].index >= 1);
    let resolution = resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &outbound,
        false,
        None,
        1_000,
    )
    .await;

    assert_eq!(resolution.path, ResolvePath::Full);
    assert_eq!(resolution.overlay, frag());
    assert!(resolution.warning.is_none());
    assert_eq!((launcher.starts, launcher.stops), (1, 1));
    assert!(!dir.path().join(store_io::PROBE_CONFIG_FILE_NAME).exists());

    let store = store_io::load(dir.path()).await.0;
    let identity = proxy_core::xray::connect::profile_identity(&outbound).expect("identity");
    let entry = store.get(&identity).expect("winner persisted");
    assert_eq!((entry.overlay, entry.last_ok_at_unix), (frag(), 1_000));
    // The probe config never carries a candidate tag that could match the session selector.
    let cfg = &launcher.config_seen[0];
    assert!(cfg["outbounds"]
        .as_array()
        .expect("outbounds")
        .iter()
        .filter_map(|o| o["tag"].as_str())
        .all(|tag| !tag.starts_with("proxy-")));
}

#[tokio::test]
async fn r2_r3_reconnect_and_restart_take_the_fast_path_from_the_stored_file() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    let fake = runner(|_, eps| eps[0].index >= 1);
    let mut launcher = MockLauncher::default();
    resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &outbound,
        false,
        None,
        1_000,
    )
    .await;

    // "Service restart": nothing but the state dir survives.
    let healthy = runner(|_, _| true);
    let mut fresh = MockLauncher::default();
    let again = resolve_and_persist(
        &mut fresh,
        &healthy,
        dir.path(),
        &outbound,
        false,
        None,
        2_000,
    )
    .await;
    assert_eq!(again.path, ResolvePath::FastPath);
    assert_eq!(again.overlay, frag());
    assert_eq!(
        healthy.calls.lock().expect("calls").as_slice(),
        &[vec![0u8]]
    );
    assert_eq!((fresh.starts, fresh.stops), (1, 1));
    let store = store_io::load(dir.path()).await.0;
    let identity = proxy_core::xray::connect::profile_identity(&outbound).expect("identity");
    assert_eq!(store.get(&identity).expect("entry").last_ok_at_unix, 2_000);
}

#[tokio::test]
async fn failed_fast_path_falls_back_to_one_full_carousel() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    seed_last_good(dir.path(), frag()).await;

    let mut launcher = MockLauncher::default();
    // Call 0 is the fast path (fails); call 1 is the full run where c2 passes.
    let fake = runner(|call, eps| call == 1 && eps[0].index == 2);
    let resolution =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 5).await;

    assert_eq!(resolution.path, ResolvePath::Full);
    let planned = plan_candidates(&outbound, None);
    assert_eq!(resolution.overlay, planned[2].overlay);
    let calls = fake.calls.lock().expect("calls").clone();
    assert_eq!(calls[0], vec![0u8]);
    assert!(
        calls[1].len() > 1,
        "full run probes the whole plan: {calls:?}"
    );
    assert_eq!((launcher.starts, launcher.stops), (2, 2));
}

#[tokio::test]
async fn full_carousel_does_not_reprobe_the_overlay_that_just_failed_fast() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    // Stored last-good is the verbatim profile: the full plan's c0 is an equal overlay.
    seed_last_good(dir.path(), ConnectOverlay::default()).await;

    let mut launcher = MockLauncher::default();
    let fake = runner(|_, _| false);
    let resolution =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 5).await;

    assert_eq!(resolution.path, ResolvePath::Exhausted);
    let calls = fake.calls.lock().expect("calls").clone();
    assert_eq!(calls[0], vec![0u8], "fast path probes the stored overlay");
    let verbatim = plan_candidates(&outbound, None)[0].index;
    assert!(
        !calls[1].contains(&verbatim),
        "equal overlay probed twice: {calls:?}"
    );
    assert!(!calls[1].is_empty());
}

#[tokio::test]
async fn force_full_skips_the_fast_path() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    seed_last_good(dir.path(), frag()).await;

    let mut launcher = MockLauncher::default();
    let fake = runner(|_, _| true);
    let resolution =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, true, None, 5).await;

    assert_eq!(resolution.path, ResolvePath::Full);
    assert_eq!(launcher.starts, 1);
    assert!(fake.calls.lock().expect("calls")[0].len() > 1);
    // First PASS in planner order is the profile itself.
    assert!(resolution.overlay.is_verbatim());
}

#[tokio::test]
async fn all_fail_connects_verbatim_with_a_typed_error_and_stops_the_core() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    let mut launcher = MockLauncher::default();
    let fake = runner(|_, _| false);
    let resolution =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 5).await;

    assert_eq!(resolution.path, ResolvePath::Exhausted);
    assert!(resolution.overlay.is_verbatim());
    let warning = resolution.warning.expect("typed warning");
    assert_eq!(warning.kind, IpcErrorKind::ConnectProbeExhausted);
    assert_eq!((launcher.starts, launcher.stops), (1, 1));
}

#[tokio::test]
async fn probe_core_that_cannot_start_is_stopped_and_reported_unavailable() {
    let dir = tempfile::tempdir().expect("dir");
    let mut launcher = MockLauncher {
        fail_start: true,
        ..Default::default()
    };
    let fake = runner(|_, _| true);
    let resolution = resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &reality_outbound(),
        false,
        None,
        5,
    )
    .await;
    assert_eq!(resolution.path, ResolvePath::Unavailable);
    assert_eq!(
        resolution.warning.expect("warning").kind,
        IpcErrorKind::Engine
    );
    // Initial launch + bounded retries on fresh port ranges; every one is stopped.
    assert_eq!((launcher.starts, launcher.stops), (3, 3));
    assert!(fake.calls.lock().expect("calls").is_empty());
    assert!(!dir.path().join(store_io::PROBE_CONFIG_FILE_NAME).exists());
}

#[test]
fn profile_outbound_prefers_the_selected_tag_then_reality() {
    let mut other = reality_outbound();
    other["tag"] = json!("proxy-ws-2");
    let direct = json!({ "tag": "direct", "protocol": "freedom" });
    let config = json!({ "outbounds": [direct, other.clone(), reality_outbound()] });
    let pick =
        |tag: Option<&str>| pick_profile_outbound(&config, tag).expect("pick")["tag"].clone();
    assert_eq!(pick(Some("proxy-ws-2")), json!("proxy-ws-2"));
    assert_eq!(pick(Some("missing")), json!("proxy-reality-1"));
    assert_eq!(pick(None), json!("proxy-reality-1"));
    assert!(pick_profile_outbound(&json!({ "outbounds": [direct] }), None).is_none());
}

#[tokio::test]
async fn store_roundtrip_is_private_atomic_and_tolerates_corruption() {
    let dir = tempfile::tempdir().expect("dir");
    assert_eq!(store_io::load(dir.path()).await.0, OverlayStore::default());

    seed_last_good(dir.path(), frag()).await;
    let path = store_io::store_path(dir.path());
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }
    assert!(!dir.path().join("connect-overlays.json.tmp").exists());
    let raw = std::fs::read_to_string(&path).expect("read");
    assert!(
        !raw.contains("node.invalid") && !raw.contains("11111111"),
        "no raw secrets: {raw}"
    );

    std::fs::write(&path, "{ not json").expect("corrupt");
    assert_eq!(store_io::load(dir.path()).await.0, OverlayStore::default());
}

#[tokio::test]
async fn a_launch_that_lost_the_port_race_is_retried_on_a_fresh_range() {
    let dir = tempfile::tempdir().expect("dir");
    let mut launcher = MockLauncher {
        fail_first: 1,
        ..Default::default()
    };
    let fake = runner(|_, _| true);
    let resolution = resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &reality_outbound(),
        false,
        None,
        5,
    )
    .await;
    assert_eq!(resolution.path, ResolvePath::Full);
    assert_eq!((launcher.starts, launcher.stops), (2, 2));
    let first_ports: Vec<u64> = launcher
        .config_seen
        .iter()
        .map(|c| c["inbounds"][0]["port"].as_u64().expect("port"))
        .collect();
    assert_eq!(first_ports.len(), 2);
}

#[tokio::test]
async fn unavailable_probe_keeps_the_stored_last_good_overlay() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    seed_last_good(dir.path(), frag()).await;
    let mut launcher = MockLauncher {
        fail_start: true,
        ..Default::default()
    };
    let fake = runner(|_, _| true);
    let resolution =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 9).await;
    assert_eq!(resolution.path, ResolvePath::Unavailable);
    assert_eq!(resolution.overlay, frag(), "R7: last-good, not verbatim");
    assert!(resolution.warning.is_some());
}

#[tokio::test]
async fn failed_last_good_then_unavailable_probe_goes_verbatim_and_counts_the_failure() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    seed_last_good(dir.path(), frag()).await;
    // Fast path runs and fails; the full run cannot launch.
    struct FlakyLauncher(MockLauncher);
    impl ProbeLauncher for FlakyLauncher {
        async fn start(&mut self, path: &Path, port: u16) -> Result<(), ProxyError> {
            self.0.fail_start = self.0.starts >= 1;
            self.0.start(path, port).await
        }
        async fn stop(&mut self) {
            self.0.stop().await;
        }
    }
    let mut launcher = FlakyLauncher(MockLauncher::default());
    let fake = runner(|_, _| false);
    let resolution =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 9).await;
    assert_eq!(resolution.path, ResolvePath::Unavailable);
    assert!(resolution.overlay.is_verbatim());
    let store = store_io::load(dir.path()).await.0;
    let identity = proxy_core::xray::connect::profile_identity(&outbound).expect("identity");
    assert_eq!(store.get(&identity).expect("entry").consecutive_failures, 1);
}

#[tokio::test]
async fn a_store_from_a_newer_version_is_ignored_and_never_overwritten() {
    let dir = tempfile::tempdir().expect("dir");
    let path = store_io::store_path(dir.path());
    let newer = r#"{"version":99,"entries":[]}"#;
    std::fs::write(&path, newer).expect("write");
    let mut launcher = MockLauncher::default();
    let fake = runner(|_, _| true);
    let resolution = resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &reality_outbound(),
        false,
        None,
        9,
    )
    .await;
    assert_eq!(resolution.path, ResolvePath::Full);
    assert_eq!(std::fs::read_to_string(&path).expect("read"), newer);
}

#[tokio::test]
async fn bind_interface_reaches_the_probe_config() {
    let dir = tempfile::tempdir().expect("dir");
    let mut launcher = MockLauncher::default();
    let fake = runner(|_, _| true);
    resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &reality_outbound(),
        true,
        Some("en0"),
        9,
    )
    .await;
    let cfg = launcher.config_seen[0].to_string();
    assert!(cfg.contains("\"interface\":\"en0\""), "{cfg}");
}

#[tokio::test]
async fn cancelling_the_resolution_leaves_no_probe_config_behind() {
    let dir = tempfile::tempdir().expect("dir");
    struct Hang;
    impl ProbeLauncher for Hang {
        async fn start(&mut self, _: &Path, _: u16) -> Result<(), ProxyError> {
            std::future::pending::<()>().await;
            Ok(())
        }
        async fn stop(&mut self) {}
    }
    let fake = runner(|_, _| true);
    let mut launcher = Hang;
    let outbound = reality_outbound();
    let run = resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 1);
    let timed = tokio::time::timeout(std::time::Duration::from_millis(200), run).await;
    assert!(timed.is_err(), "launch hangs, future is dropped");
    assert!(!dir.path().join(store_io::PROBE_CONFIG_FILE_NAME).exists());
}

#[tokio::test]
async fn a_core_that_never_listens_is_relaunched_once_then_reported_unavailable() {
    let dir = tempfile::tempdir().expect("dir");
    let mut launcher = MockLauncher {
        fail_start: true,
        fail_code: Some("connect.probe_core_not_listening"),
        ..Default::default()
    };
    let fake = runner(|_, _| true);
    let resolution = resolve_and_persist(
        &mut launcher,
        &fake,
        dir.path(),
        &reality_outbound(),
        false,
        None,
        5,
    )
    .await;
    assert_eq!(resolution.path, ResolvePath::Unavailable);
    let warning = resolution.warning.expect("typed warning");
    assert_eq!(warning.kind, IpcErrorKind::Engine);
    assert_eq!(warning.code, "connect.probe_core_not_listening");
    // Bounded: a wedged core is not relaunched on every retry slot.
    assert_eq!((launcher.starts, launcher.stops), (2, 2));
    assert!(fake.calls.lock().expect("calls").is_empty());
    assert!(!dir.path().join(store_io::PROBE_CONFIG_FILE_NAME).exists());
}

#[tokio::test]
async fn a_slow_first_launch_recovers_on_the_retry_and_the_next_connect_is_not_stuck() {
    let dir = tempfile::tempdir().expect("dir");
    let outbound = reality_outbound();
    let mut launcher = MockLauncher {
        fail_first: 1,
        fail_code: Some("connect.probe_core_not_listening"),
        ..Default::default()
    };
    let fake = runner(|_, _| true);
    let first =
        resolve_and_persist(&mut launcher, &fake, dir.path(), &outbound, false, None, 5).await;
    assert_eq!(first.path, ResolvePath::Full);

    // An unavailable probe never poisons the store: after a failed connect the
    // following one runs the full carousel again.
    let other = tempfile::tempdir().expect("dir");
    let mut broken = MockLauncher {
        fail_start: true,
        fail_code: Some("connect.probe_core_not_listening"),
        ..Default::default()
    };
    let down =
        resolve_and_persist(&mut broken, &fake, other.path(), &outbound, false, None, 6).await;
    assert_eq!(down.path, ResolvePath::Unavailable);
    let mut healthy = MockLauncher::default();
    let again =
        resolve_and_persist(&mut healthy, &fake, other.path(), &outbound, false, None, 7).await;
    assert_eq!(again.path, ResolvePath::Full);
}
