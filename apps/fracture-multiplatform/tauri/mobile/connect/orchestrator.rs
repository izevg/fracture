//! Android connect carousel orchestration (canon.connect-carousel C5-C7).
//!
//! Orchestrates only: planning, config building, verdict and the persisted
//! overlay store all live in `proxy-core`, probe I/O in `proxy-probe`, and the
//! probe core itself is started by Kotlin through [`ProbeCore`]. Every
//! collaborator is a trait so the sequencing is testable without a device.

use std::future::Future;
use std::time::{Duration, Instant};

use proxy_core::xray::connect::plan::{probe_port, ProbeConfigError};
use proxy_core::xray::connect::{
    build_probe_config, plan_candidates, profile_identity, verdict, Candidate, CandidateResult,
    ConnectMethodSource, ConnectMethodStatus, ConnectOverlay, OverlayStore, OverlayTarget,
    ProbeVerdict, ProfileIdentity,
};
use proxy_core::{IpcErrorKind, ProxyError};
use proxy_probe::{ProbeEndpoint, ProbeLimits};
use serde_json::Value;

pub use crate::android::vpn_plugin::ProbeCoreError;

const PROBE_SESSION_ACTIVE_CODE: &str = "connect.probe_session_active";

/// Kotlin probe-core lifecycle (`startProbeCore` / `stopProbeCore`).
pub trait ProbeCore {
    fn start(&self, config_json: String)
        -> impl Future<Output = Result<(), ProbeCoreError>> + Send;
    fn stop(&self) -> impl Future<Output = Result<(), ProbeCoreError>> + Send;
}

/// The only probe I/O (`proxy-probe`).
pub trait ProbeRunner {
    fn run(
        &self,
        endpoints: Vec<ProbeEndpoint>,
        limits: ProbeLimits,
    ) -> impl Future<Output = Vec<CandidateResult>> + Send;
}

/// Clock, free loopback ports and per-run credentials.
pub trait ProbeEnv {
    fn now_unix(&self) -> u64;
    /// First port of `count` consecutive free loopback ports. Binds sockets, so
    /// implementations must keep the work off the async worker.
    fn free_port_range(&self, count: u8) -> impl Future<Output = Option<u16>> + Send;
    /// Per-run random SOCKS credentials (user, pass).
    fn random_auth(&self) -> (String, String);
}

/// Persistence of the overlay store (app data dir).
pub trait OverlayStoreIo {
    fn load(&self) -> OverlayStore;
    fn save(&self, store: &OverlayStore) -> Result<(), String>;
}

/// How the connect method was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolutionKind {
    /// User chose a transport tuning profile: carousel disabled (C8).
    Skipped,
    /// Last-good overlay verified inside the fast-path budget (C7).
    FastPath,
    /// Full carousel produced a winner.
    Carousel { winner: u8 },
    /// Nothing passed: profile verbatim, typed error to surface.
    Exhausted(ProxyError),
    /// The probe could not run (rejected, core failed, unusable profile): profile verbatim.
    Unavailable(ProxyError),
    /// The connect generation went stale (user Disconnect): nothing was stored, no probe
    /// core is left running, and the caller must not start a session.
    Cancelled,
}

/// Overlay to start the session with, plus what to report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub overlay: ConnectOverlay,
    /// Profile the overlay was verified for; `None` when the profile cannot be identified.
    pub identity: Option<ProfileIdentity>,
    pub status: ConnectMethodStatus,
    pub kind: ResolutionKind,
    pub elapsed: Duration,
}

impl ResolutionKind {
    /// The typed outcome the UI matches on (C7); `None` when connect is proven, skipped or
    /// cancelled, so the next success clears a previous failure.
    #[must_use]
    pub fn status_error_kind(&self) -> Option<IpcErrorKind> {
        match self {
            Self::Exhausted(_) => Some(IpcErrorKind::ConnectProbeExhausted),
            Self::Unavailable(_) => Some(IpcErrorKind::ConnectProbeUnavailable),
            Self::Skipped | Self::FastPath | Self::Carousel { .. } | Self::Cancelled => None,
        }
    }
}

impl Resolution {
    /// The overlay bound to its profile, as the session config builder takes it.
    #[must_use]
    pub fn target(&self) -> Option<OverlayTarget<'_>> {
        self.identity.as_ref().map(|identity| OverlayTarget {
            identity,
            overlay: &self.overlay,
        })
    }

    /// Redacted one-line description for logs: variant and error code only, never the
    /// `ProxyError` debug context.
    #[must_use]
    pub fn describe(&self) -> String {
        match &self.kind {
            ResolutionKind::Skipped => "skipped".to_string(),
            ResolutionKind::FastPath => "fast_path".to_string(),
            ResolutionKind::Carousel { winner } => format!("carousel winner={winner}"),
            ResolutionKind::Exhausted(e) => format!("exhausted code={}", e.code),
            ResolutionKind::Unavailable(e) => format!("unavailable code={}", e.code),
            ResolutionKind::Cancelled => "cancelled".to_string(),
        }
    }

    /// The probe was refused because Kotlin still counts a VPN session as live.
    #[must_use]
    pub fn is_session_active(&self) -> bool {
        matches!(&self.kind, ResolutionKind::Unavailable(e) if e.code == PROBE_SESSION_ACTIVE_CODE)
    }

    #[cfg(test)]
    /// Typed error of a degraded resolution; `None` when connect is proven or skipped.
    #[must_use]
    pub fn error(&self) -> Option<&ProxyError> {
        match &self.kind {
            ResolutionKind::Exhausted(e) | ResolutionKind::Unavailable(e) => Some(e),
            _ => None,
        }
    }
}

/// Input for one resolution.
pub struct ResolveRequest<'a> {
    /// First built `proxy-*` outbound, no overlay applied.
    pub profile_outbound: &'a Value,
    /// Collapse re-probe: ignore the stored overlay and run the whole carousel.
    pub forced_full: bool,
    /// Non-`Off` transport tuning profile: user intent wins.
    pub carousel_enabled: bool,
    /// Cancel token (connect generation gone stale), polled before every probe core start
    /// and before anything is persisted (amend1 R6).
    pub cancelled: &'a (dyn Fn() -> bool + Send + Sync),
}

/// Why one probe lifecycle produced no verdict.
enum ProbeStop {
    Cancelled,
    Failed(ProxyError),
}

impl From<ProxyError> for ProbeStop {
    fn from(error: ProxyError) -> Self {
        Self::Failed(error)
    }
}

pub struct Orchestrator<'a, C, R, E, S> {
    pub core: &'a C,
    pub runner: &'a R,
    pub env: &'a E,
    pub store: &'a S,
}

impl<C, R, E, S> Orchestrator<'_, C, R, E, S>
where
    C: ProbeCore,
    R: ProbeRunner,
    E: ProbeEnv,
    S: OverlayStoreIo,
{
    /// Runs C7: fast path on the stored overlay, else the full carousel.
    /// Never fails: every failure degrades to the profile verbatim plus a typed error.
    pub async fn resolve(&self, request: &ResolveRequest<'_>) -> Resolution {
        let mut resolution = self.resolve_overlay(request).await;
        resolution.identity = profile_identity(request.profile_outbound);
        resolution
    }

    async fn resolve_overlay(&self, request: &ResolveRequest<'_>) -> Resolution {
        let started = Instant::now();
        let finish = |overlay, kind: ResolutionKind, now| {
            let source = if overlay == ConnectOverlay::default() {
                ConnectMethodSource::Profile
            } else {
                ConnectMethodSource::Overlay
            };
            Resolution {
                overlay,
                identity: None,
                status: ConnectMethodStatus {
                    source,
                    probing: false,
                    last_probe_unix: now,
                    error_kind: kind.status_error_kind(),
                },
                kind,
                elapsed: started.elapsed(),
            }
        };

        let cancelled = || (request.cancelled)();
        let cancelled_resolution =
            || finish(ConnectOverlay::default(), ResolutionKind::Cancelled, None);
        if cancelled() {
            return cancelled_resolution();
        }
        if !request.carousel_enabled {
            return finish(ConnectOverlay::default(), ResolutionKind::Skipped, None);
        }
        let Some(identity) = profile_identity(request.profile_outbound) else {
            let error = ProxyError::new(
                IpcErrorKind::Internal,
                "connect.profile_unusable",
                "Connection profile cannot be probed",
            );
            return finish(
                ConnectOverlay::default(),
                ResolutionKind::Unavailable(error),
                None,
            );
        };

        let mut store = self.store.load();
        let stored_overlay = store.get(&identity).map(|entry| entry.overlay);
        let last_good = if request.forced_full {
            None
        } else {
            stored_overlay
        };
        // amend1 R7: when the probe cannot run at all (session/another probe active,
        // core failed) the stored last-good overlay is the best known method, not the
        // bare profile; with no stored overlay this is the profile verbatim. Once the
        // stored overlay failed in this very run it is not "good" any more: verbatim.
        let unavailable = |error, stored_failed_now: bool| {
            // forced_full: the stored overlay is what just collapsed, not last-good.
            let fallback = if stored_failed_now || request.forced_full {
                ConnectOverlay::default()
            } else {
                stored_overlay.unwrap_or_default()
            };
            finish(fallback, ResolutionKind::Unavailable(error), None)
        };
        let mut fast_path_failed = false;

        if let Some(overlay) = last_good {
            let candidates: Vec<Candidate> =
                plan_candidates(request.profile_outbound, Some(&overlay))
                    .into_iter()
                    .take(1)
                    .collect();
            match self
                .probe(request, &candidates, ProbeLimits::fast_path())
                .await
            {
                Ok(ProbeVerdict::Winner { overlay, .. }) => {
                    if cancelled() {
                        return cancelled_resolution();
                    }
                    let now = self.env.now_unix();
                    self.remember(&mut store, identity, overlay, now);
                    log::info!("connect overlay: fast path");
                    return finish(overlay, ResolutionKind::FastPath, Some(now));
                }
                Ok(ProbeVerdict::AllFailed) => {
                    if cancelled() {
                        return cancelled_resolution();
                    }
                    log::info!("connect overlay: fast path failed, running full carousel");
                    fast_path_failed = true;
                    store.mark_failed(&identity);
                    // Persist the failure on every path, including a later Unavailable.
                    self.persist(&store);
                }
                Err(ProbeStop::Cancelled) => return cancelled_resolution(),
                Err(ProbeStop::Failed(error)) => return unavailable(error, false),
            }
        }

        // The stored overlay already failed (or is being replaced): plan without it.
        let candidates = plan_candidates(request.profile_outbound, None);
        match self.probe(request, &candidates, ProbeLimits::full()).await {
            Ok(ProbeVerdict::Winner { index, overlay }) => {
                if cancelled() {
                    return cancelled_resolution();
                }
                let now = self.env.now_unix();
                self.remember(&mut store, identity, overlay, now);
                log::info!("connect overlay: carousel winner index={index}");
                finish(
                    overlay,
                    ResolutionKind::Carousel { winner: index },
                    Some(now),
                )
            }
            Ok(ProbeVerdict::AllFailed) => {
                if cancelled() {
                    return cancelled_resolution();
                }
                let now = self.env.now_unix();
                // One failure per run: the fast path already counted its miss.
                if !fast_path_failed {
                    store.mark_failed(&identity);
                }
                self.persist(&store);
                log::warn!("connect overlay: all candidates failed, using profile verbatim");
                let error = ProxyError::new(
                    IpcErrorKind::ConnectProbeExhausted,
                    "connect.probe_exhausted",
                    "No connection method passed the reachability check",
                );
                finish(
                    ConnectOverlay::default(),
                    ResolutionKind::Exhausted(error),
                    Some(now),
                )
            }
            Err(ProbeStop::Cancelled) => cancelled_resolution(),
            Err(ProbeStop::Failed(error)) => unavailable(error, fast_path_failed),
        }
    }

    fn remember(
        &self,
        store: &mut OverlayStore,
        identity: proxy_core::xray::connect::ProfileIdentity,
        overlay: ConnectOverlay,
        now: u64,
    ) {
        store.upsert_ok(identity, overlay, now);
        self.persist(store);
    }

    fn persist(&self, store: &OverlayStore) {
        if let Err(error) = self.store.save(store) {
            log::warn!("[fracture] connect overlay store not saved: {error}");
        }
    }

    /// One probe core lifecycle: start, run, stop. The core is stopped on every path
    /// that started it, including a runner that returned nothing.
    async fn probe(
        &self,
        request: &ResolveRequest<'_>,
        candidates: &[Candidate],
        limits: ProbeLimits,
    ) -> Result<ProbeVerdict, ProbeStop> {
        let profile_outbound = request.profile_outbound;
        let count = u8::try_from(candidates.len()).unwrap_or(u8::MAX);
        let first_port = self.env.free_port_range(count).await.ok_or_else(|| {
            ProxyError::new(
                IpcErrorKind::Internal,
                "connect.probe_ports",
                "No free loopback ports for the connection check",
            )
        })?;
        let (user, pass) = self.env.random_auth();
        // Android: the app is excluded from its own VPN, so probe sockets are already
        // direct; no interface binding.
        let config = build_probe_config(
            profile_outbound,
            candidates,
            first_port,
            (&user, &pass),
            None,
        )
        .map_err(ProxyError::from)?;
        let config_json = serde_json::to_string(&config).map_err(|error| {
            ProxyError::with_debug(
                IpcErrorKind::Internal,
                "connect.probe_config",
                "Connection check config could not be encoded",
                error.to_string(),
            )
        })?;

        // The last look before a core exists: a stale generation starts nothing.
        if (request.cancelled)() {
            return Err(ProbeStop::Cancelled);
        }
        let core_started = Instant::now();
        if let Err(error) = self.core.start(config_json).await {
            // A refused start owns nothing; a failed one may have left a partial core.
            if matches!(error, ProbeCoreError::Failed(_)) {
                self.stop_best_effort().await;
            }
            return Err(match error {
                ProbeCoreError::StopRequested => ProbeStop::Cancelled,
                other => ProbeStop::Failed(probe_core_error(other)),
            });
        }
        if (request.cancelled)() {
            // Disconnect landed while the core was starting: take it straight back down.
            self.stop_best_effort().await;
            return Err(ProbeStop::Cancelled);
        }

        let endpoints: Vec<ProbeEndpoint> = candidates
            .iter()
            .map(|candidate| {
                // The config builder already rejected an overflowing range.
                let socks_port = probe_port(first_port, candidate.index).ok_or_else(|| {
                    ProxyError::from(ProbeConfigError::PortOverflow {
                        first_port,
                        index: candidate.index,
                    })
                })?;
                Ok(ProbeEndpoint {
                    index: candidate.index,
                    socks_port,
                    user: user.clone(),
                    pass: pass.clone(),
                })
            })
            .collect::<Result<_, ProxyError>>()?;
        let run_started = Instant::now();
        log::info!(
            "connect probe: candidates={} budget_ms={} core_start_ms={}",
            candidates.len(),
            limits.run_budget.as_millis(),
            core_started.elapsed().as_millis()
        );
        let results = self.runner.run(endpoints, limits).await;
        log::info!(
            "connect probe: run_ms={}",
            run_started.elapsed().as_millis()
        );
        for result in &results {
            let origin = candidates
                .iter()
                .find(|candidate| candidate.index == result.index)
                .map(|candidate| candidate.origin);
            log::info!(
                "connect probe: origin={origin:?} {}",
                proxy_probe::summarize(result)
            );
        }

        // The observed results stay valid if the stop reports an error: session start
        // runs its own leftover-core barrier before it touches libXray.
        self.stop_best_effort().await;
        if (request.cancelled)() {
            return Err(ProbeStop::Cancelled);
        }
        Ok(verdict(candidates, &results))
    }

    async fn stop_best_effort(&self) {
        if let Err(error) = self.core.stop().await {
            log::warn!("[fracture] stopProbeCore failed: {error}");
        }
    }
}

fn probe_core_error(error: ProbeCoreError) -> ProxyError {
    match error {
        ProbeCoreError::SessionActive => ProxyError::new(
            IpcErrorKind::ServiceBusy,
            PROBE_SESSION_ACTIVE_CODE,
            "A VPN session is active; the connection check was not started",
        ),
        ProbeCoreError::AlreadyRunning => ProxyError::new(
            IpcErrorKind::ServiceBusy,
            "connect.probe_already_running",
            "A connection check is already running",
        ),
        // Handled as a cancellation by the caller; kept total for the compiler.
        ProbeCoreError::StopRequested => ProxyError::new(
            IpcErrorKind::ServiceBusy,
            "connect.probe_stop_requested",
            "The connection check was stopped",
        ),
        ProbeCoreError::Failed(detail) => ProxyError::with_debug(
            IpcErrorKind::Engine,
            "connect.probe_core_failed",
            "The connection check engine failed",
            detail,
        ),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};

    use proxy_core::consts::net::{
        PROBE_URL_BULK_256K, PROBE_URL_CF_TRACE, PROBE_URL_GOOGLE_DNS, PROBE_URL_GSTATIC_204,
    };
    use proxy_core::xray::connect::{TargetResult, UtlsFingerprint};
    use serde_json::json;

    use super::*;

    fn outbound() -> Value {
        json!({
            "tag": "proxy-0",
            "protocol": "vless",
            "settings": { "vnext": [{
                "address": "203.0.113.9", "port": 443,
                "users": [{ "id": "11111111-1111-1111-1111-111111111111", "encryption": "none" }]
            }]},
            "streamSettings": {
                "network": "xhttp",
                "security": "reality",
                "realitySettings": { "serverName": "sni.example", "fingerprint": "chrome" },
                "xhttpSettings": { "path": "/p" }
            }
        })
    }

    #[derive(Default)]
    struct FakeCore {
        calls: Mutex<Vec<&'static str>>,
        start_error: Mutex<Option<ProbeCoreError>>,
        /// Fails only the start calls from this 0-based index on.
        start_error_from: Mutex<Option<(usize, ProbeCoreError)>>,
    }

    impl FakeCore {
        fn calls(&self) -> Vec<&'static str> {
            self.calls.lock().unwrap().clone()
        }
    }

    impl ProbeCore for FakeCore {
        async fn start(&self, config_json: String) -> Result<(), ProbeCoreError> {
            // The probe core config never carries a tun inbound or the session selector.
            assert!(!config_json.contains("\"tun\""));
            let index = self.calls().iter().filter(|c| **c == "start").count();
            self.calls.lock().unwrap().push("start");
            if let Some((from, error)) = self.start_error_from.lock().unwrap().clone() {
                if index >= from {
                    return Err(error);
                }
            }
            match self.start_error.lock().unwrap().clone() {
                Some(error) => Err(error),
                None => Ok(()),
            }
        }

        async fn stop(&self) -> Result<(), ProbeCoreError> {
            self.calls.lock().unwrap().push("stop");
            Ok(())
        }
    }

    /// Candidates listed in `passing` pass every target; the rest fail all.
    struct FakeRunner {
        passing: Vec<u8>,
        runs: Mutex<Vec<(Vec<u8>, ProbeLimits)>>,
        /// Raised when a run starts: the user hits Disconnect mid-probe.
        cancel_on_run: Option<Arc<AtomicBool>>,
    }

    impl FakeRunner {
        fn new(passing: &[u8]) -> Self {
            Self {
                passing: passing.to_vec(),
                runs: Mutex::new(Vec::new()),
                cancel_on_run: None,
            }
        }
    }

    fn target(url: &str, ok: bool, bytes: u64) -> TargetResult {
        TargetResult {
            url: url.into(),
            ok,
            status: Some(200),
            bytes,
            elapsed_ms: 10,
            transfer_ms: None,
            error_kind: None,
        }
    }

    impl ProbeRunner for FakeRunner {
        async fn run(
            &self,
            endpoints: Vec<ProbeEndpoint>,
            limits: ProbeLimits,
        ) -> Vec<CandidateResult> {
            if let Some(flag) = &self.cancel_on_run {
                flag.store(true, Ordering::SeqCst);
            }
            self.runs
                .lock()
                .unwrap()
                .push((endpoints.iter().map(|e| e.index).collect(), limits));
            endpoints
                .iter()
                .map(|e| {
                    let ok = self.passing.contains(&e.index);
                    CandidateResult {
                        index: e.index,
                        targets: vec![
                            target(PROBE_URL_CF_TRACE, ok, 0),
                            target(PROBE_URL_GOOGLE_DNS, ok, 0),
                            target(PROBE_URL_GSTATIC_204, ok, 0),
                            target(PROBE_URL_BULK_256K, ok, 262_144),
                        ],
                    }
                })
                .collect()
        }
    }

    struct FakeEnv;

    impl ProbeEnv for FakeEnv {
        fn now_unix(&self) -> u64 {
            1_700_000_000
        }
        async fn free_port_range(&self, _count: u8) -> Option<u16> {
            Some(30_000)
        }
        fn random_auth(&self) -> (String, String) {
            ("u".into(), "p".into())
        }
    }

    #[derive(Default)]
    struct MemStore(Mutex<OverlayStore>);

    impl OverlayStoreIo for MemStore {
        fn load(&self) -> OverlayStore {
            self.0.lock().unwrap().clone()
        }
        fn save(&self, store: &OverlayStore) -> Result<(), String> {
            *self.0.lock().unwrap() = store.clone();
            Ok(())
        }
    }

    fn never_cancelled() -> bool {
        false
    }

    fn request(outbound: &Value) -> ResolveRequest<'_> {
        ResolveRequest {
            profile_outbound: outbound,
            forced_full: false,
            carousel_enabled: true,
            cancelled: &never_cancelled,
        }
    }

    async fn resolve(
        core: &FakeCore,
        runner: &FakeRunner,
        store: &MemStore,
        outbound: &Value,
        forced_full: bool,
    ) -> Resolution {
        Orchestrator {
            core,
            runner,
            env: &FakeEnv,
            store,
        }
        .resolve(&ResolveRequest {
            forced_full,
            ..request(outbound)
        })
        .await
    }

    #[tokio::test]
    async fn full_carousel_picks_first_pass_persists_and_stops_the_core() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        // c0 = profile verbatim fails, c1 (first supplement) passes.
        let runner = FakeRunner::new(&[1, 2]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(resolution.kind, ResolutionKind::Carousel { winner: 1 });
        assert_eq!(resolution.status.source, ConnectMethodSource::Overlay);
        assert_eq!(resolution.status.last_probe_unix, Some(1_700_000_000));
        assert_eq!(resolution.status.error_kind, None);
        assert!(!resolution.overlay.is_verbatim());
        assert_eq!(core.calls(), ["start", "stop"]);
        let identity = profile_identity(&outbound).expect("identity");
        let saved = store.load();
        assert_eq!(
            saved.get(&identity).expect("entry").overlay,
            resolution.overlay
        );
        let runs = runner.runs.lock().unwrap();
        assert_eq!(runs[0].1, ProbeLimits::full());
        assert!(runs[0].0.len() > 1);
    }

    #[tokio::test]
    async fn profile_passing_keeps_verbatim_overlay_and_profile_source() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let runner = FakeRunner::new(&[0, 1]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(resolution.kind, ResolutionKind::Carousel { winner: 0 });
        assert!(resolution.overlay.is_verbatim());
        assert_eq!(resolution.status.source, ConnectMethodSource::Profile);
    }

    #[tokio::test]
    async fn stored_overlay_uses_fast_path_with_one_candidate() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let identity = profile_identity(&outbound).expect("identity");
        let stored = ConnectOverlay {
            hello_fragment: true,
            ..Default::default()
        };
        store.0.lock().unwrap().upsert_ok(identity, stored, 10);
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(resolution.kind, ResolutionKind::FastPath);
        assert_eq!(resolution.overlay, stored);
        let runs = runner.runs.lock().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].0, vec![0]);
        assert_eq!(runs[0].1, ProbeLimits::fast_path());
        assert_eq!(core.calls(), ["start", "stop"]);
    }

    #[tokio::test]
    async fn failed_fast_path_falls_back_to_full_carousel_without_the_stored_overlay() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let identity = profile_identity(&outbound).expect("identity");
        let stored = ConnectOverlay {
            fingerprint: Some(UtlsFingerprint::Safari),
            ..Default::default()
        };
        store
            .0
            .lock()
            .unwrap()
            .upsert_ok(identity.clone(), stored, 10);
        // Fast path (index 0 of the 1-candidate run) fails; full run candidate 1 passes.
        let runner = FakeRunner::new(&[1]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(resolution.kind, ResolutionKind::Carousel { winner: 1 });
        assert_ne!(resolution.overlay, stored);
        assert_eq!(core.calls(), ["start", "stop", "start", "stop"]);
        let runs = runner.runs.lock().unwrap();
        assert_eq!(runs[0].0, vec![0]);
        assert_eq!(runs[1].1, ProbeLimits::full());
        assert_eq!(
            store
                .load()
                .get(&identity)
                .expect("entry")
                .consecutive_failures,
            0
        );
    }

    #[tokio::test]
    async fn forced_full_ignores_the_stored_overlay() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let identity = profile_identity(&outbound).expect("identity");
        store.0.lock().unwrap().upsert_ok(
            identity,
            ConnectOverlay {
                hello_fragment: true,
                ..Default::default()
            },
            10,
        );
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, true).await;

        assert_eq!(resolution.kind, ResolutionKind::Carousel { winner: 0 });
        let runs = runner.runs.lock().unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].1, ProbeLimits::full());
    }

    #[tokio::test]
    async fn all_fail_keeps_profile_verbatim_and_reports_typed_error() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let runner = FakeRunner::new(&[]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert!(resolution.overlay.is_verbatim());
        assert_eq!(resolution.status.source, ConnectMethodSource::Profile);
        let error = resolution.error().expect("typed error");
        assert_eq!(error.kind, IpcErrorKind::ConnectProbeExhausted);
        assert_eq!(
            resolution.status.error_kind,
            Some(IpcErrorKind::ConnectProbeExhausted)
        );
        assert!(matches!(resolution.kind, ResolutionKind::Exhausted(_)));
        assert_eq!(core.calls(), ["start", "stop"]);
        // Nothing was proven, so nothing is remembered as good.
        assert!(store.load().entries.is_empty());
    }

    #[tokio::test]
    async fn probe_is_rejected_while_a_session_is_active_and_never_runs() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        *core.start_error.lock().unwrap() = Some(ProbeCoreError::SessionActive);
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert!(runner.runs.lock().unwrap().is_empty());
        // A refused start owns nothing: the session's core must not be stopped.
        assert_eq!(core.calls(), ["start"]);
        assert!(resolution.overlay.is_verbatim());
        let error = resolution.error().expect("typed error");
        assert_eq!(error.kind, IpcErrorKind::ServiceBusy);
        assert_eq!(error.code, PROBE_SESSION_ACTIVE_CODE);
        assert!(resolution.is_session_active());
        assert_eq!(
            resolution.status.error_kind,
            Some(IpcErrorKind::ConnectProbeUnavailable)
        );
    }

    #[tokio::test]
    async fn unavailable_probe_falls_back_to_the_stored_last_good_overlay() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let identity = profile_identity(&outbound).expect("identity");
        let stored = ConnectOverlay {
            hello_fragment: true,
            ..Default::default()
        };
        store.0.lock().unwrap().upsert_ok(identity, stored, 10);
        *core.start_error.lock().unwrap() = Some(ProbeCoreError::SessionActive);
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(resolution.overlay, stored);
        assert_eq!(resolution.status.source, ConnectMethodSource::Overlay);
        assert!(matches!(resolution.kind, ResolutionKind::Unavailable(_)));
        assert!(runner.runs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn forced_full_unavailable_is_verbatim_not_the_collapsed_overlay() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let identity = profile_identity(&outbound).expect("identity");
        store.0.lock().unwrap().upsert_ok(
            identity,
            ConnectOverlay {
                hello_fragment: true,
                ..Default::default()
            },
            10,
        );
        *core.start_error.lock().unwrap() = Some(ProbeCoreError::SessionActive);
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, true).await;

        assert_eq!(resolution.overlay, ConnectOverlay::default());
        assert_eq!(resolution.status.source, ConnectMethodSource::Profile);
        assert_eq!(
            resolution.status.error_kind,
            Some(IpcErrorKind::ConnectProbeUnavailable)
        );
    }

    #[tokio::test]
    async fn fast_path_miss_then_exhausted_full_run_counts_one_failure() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let identity = profile_identity(&outbound).expect("identity");
        stored_with_overlay(&store, &outbound);
        let before = store
            .load()
            .get(&identity)
            .expect("entry")
            .consecutive_failures;
        let runner = FakeRunner::new(&[]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert!(matches!(resolution.kind, ResolutionKind::Exhausted(_)));
        assert_eq!(
            store
                .load()
                .get(&identity)
                .expect("entry")
                .consecutive_failures,
            before + 1
        );
    }

    #[tokio::test]
    async fn failed_core_start_is_cleaned_up_and_reported_as_engine_error() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        *core.start_error.lock().unwrap() = Some(ProbeCoreError::Failed("boom".into()));
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(core.calls(), ["start", "stop"]);
        assert_eq!(
            resolution.error().expect("error").kind,
            IpcErrorKind::Engine
        );
        assert!(runner.runs.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn user_tuning_profile_disables_the_carousel() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let runner = FakeRunner::new(&[0]);

        let resolution = Orchestrator {
            core: &core,
            runner: &runner,
            env: &FakeEnv,
            store: &store,
        }
        .resolve(&ResolveRequest {
            carousel_enabled: false,
            ..request(&outbound)
        })
        .await;

        assert_eq!(resolution.kind, ResolutionKind::Skipped);
        assert!(core.calls().is_empty());
        assert!(resolution.error().is_none());
    }

    fn stored_with_overlay(store: &MemStore, outbound: &Value) -> ConnectOverlay {
        let stored = ConnectOverlay {
            hello_fragment: true,
            ..Default::default()
        };
        let identity = profile_identity(outbound).expect("identity");
        store.0.lock().unwrap().upsert_ok(identity, stored, 10);
        stored
    }

    #[tokio::test]
    async fn disconnect_during_fast_path_starts_no_second_core_and_stores_nothing() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        stored_with_overlay(&store, &outbound);
        let before = store.load();
        let flag = Arc::new(AtomicBool::new(false));
        // The fast path would fail (only candidate 1 passes), the full run would win.
        let mut runner = FakeRunner::new(&[1]);
        runner.cancel_on_run = Some(flag.clone());
        let is_cancelled = {
            let flag = flag.clone();
            move || flag.load(Ordering::SeqCst)
        };

        let resolution = Orchestrator {
            core: &core,
            runner: &runner,
            env: &FakeEnv,
            store: &store,
        }
        .resolve(&ResolveRequest {
            cancelled: &is_cancelled,
            ..request(&outbound)
        })
        .await;

        assert_eq!(resolution.kind, ResolutionKind::Cancelled);
        assert_eq!(core.calls(), ["start", "stop"], "no second core.start");
        assert_eq!(runner.runs.lock().unwrap().len(), 1);
        assert_eq!(store.load(), before, "a cancelled run persists nothing");
    }

    #[tokio::test]
    async fn a_start_overtaken_by_a_stop_is_a_cancellation_not_an_error() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        *core.start_error.lock().unwrap() = Some(ProbeCoreError::StopRequested);
        let runner = FakeRunner::new(&[0]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert_eq!(resolution.kind, ResolutionKind::Cancelled);
        assert_eq!(core.calls(), ["start"], "a refused start owns nothing");
        assert!(runner.runs.lock().unwrap().is_empty());
        assert!(store.load().entries.is_empty());
    }

    #[tokio::test]
    async fn already_cancelled_request_starts_no_core_at_all() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let runner = FakeRunner::new(&[0]);
        let cancelled = || true;

        let resolution = Orchestrator {
            core: &core,
            runner: &runner,
            env: &FakeEnv,
            store: &store,
        }
        .resolve(&ResolveRequest {
            cancelled: &cancelled,
            ..request(&outbound)
        })
        .await;

        assert_eq!(resolution.kind, ResolutionKind::Cancelled);
        assert!(core.calls().is_empty());
        assert!(store.load().entries.is_empty());
    }

    #[tokio::test]
    async fn cancel_while_the_full_carousel_runs_drops_the_winner() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        let flag = Arc::new(AtomicBool::new(false));
        let mut runner = FakeRunner::new(&[1]);
        runner.cancel_on_run = Some(flag.clone());
        let is_cancelled = {
            let flag = flag.clone();
            move || flag.load(Ordering::SeqCst)
        };

        let resolution = Orchestrator {
            core: &core,
            runner: &runner,
            env: &FakeEnv,
            store: &store,
        }
        .resolve(&ResolveRequest {
            cancelled: &is_cancelled,
            ..request(&outbound)
        })
        .await;

        assert_eq!(resolution.kind, ResolutionKind::Cancelled);
        // The probe core is stopped on the cancelled path too.
        assert_eq!(core.calls(), ["start", "stop"]);
        assert!(store.load().entries.is_empty());
    }

    #[tokio::test]
    async fn unavailable_full_run_after_a_failed_fast_path_is_verbatim() {
        let (core, store, outbound) = (FakeCore::default(), MemStore::default(), outbound());
        stored_with_overlay(&store, &outbound);
        // Fast path runs and fails; the full run's core is refused (session active).
        *core.start_error_from.lock().unwrap() = Some((1, ProbeCoreError::SessionActive));
        let runner = FakeRunner::new(&[]);

        let resolution = resolve(&core, &runner, &store, &outbound, false).await;

        assert!(matches!(resolution.kind, ResolutionKind::Unavailable(_)));
        assert!(
            resolution.overlay.is_verbatim(),
            "the just-failed stored overlay must not be reused"
        );
        assert_eq!(resolution.status.source, ConnectMethodSource::Profile);
    }
}
