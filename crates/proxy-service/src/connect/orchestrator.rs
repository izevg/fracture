//! Carousel orchestration. canon.connect-carousel C5, C7.
//!
//! plan (proxy-core) -> probe config -> probe core (a second short-lived child) ->
//! `proxy_probe` runner -> verdict (proxy-core) -> probe core stopped, always.
//! Process launch and probe I/O sit behind traits so the policy is testable
//! without xray or a network.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use proxy_core::xray::connect::plan::probe_port;
use proxy_core::xray::connect::probe::PROBE_MAX_CANDIDATES;
use proxy_core::xray::connect::{
    build_probe_config, plan_candidates_scoped, profile_identity, verdict, Candidate,
    CandidateOrigin, CandidateResult, ConnectOverlay, OverlayTarget, PlanScope, ProbeVerdict,
    ProfileIdentity, PROBE_TARGETS,
};
use proxy_core::{IpcErrorKind, ProxyError};
use proxy_probe::{ProbeEndpoint, ProbeLimits};
use serde_json::Value;
use tokio::net::TcpListener;
use uuid::Uuid;

use super::report;
use super::store_io;
use crate::runtime::engine::XrayEngine;

/// How long the probe core gets to open its first inbound. A cold xray start on
/// a loaded host (geodata, six inbounds, antivirus scan) routinely exceeds 3 s;
/// a core that is merely slow must not make the whole carousel unavailable.
const PROBE_CORE_LISTEN_BUDGET: Duration = Duration::from_secs(5);
const PROBE_CORE_LISTEN_POLL: Duration = Duration::from_millis(100);
const PORT_RANGE_ATTEMPTS: usize = 20;
/// The free-port probe is bind-then-drop, so another process can take a port
/// before the probe core binds it: relaunch on a fresh range this many times.
const PROBE_LAUNCH_RETRIES: usize = 2;
/// Error code of a probe core that stayed alive but never listened. Used both
/// where the error is built and where the relaunch policy matches it.
const NOT_LISTENING_CODE: &str = "connect.probe_core_not_listening";

/// Starts and stops the probe core.
pub trait ProbeLauncher {
    /// Starts the probe core on `config_path` and returns once `first_port` accepts.
    fn start(
        &mut self,
        config_path: &Path,
        first_port: u16,
    ) -> impl std::future::Future<Output = Result<(), ProxyError>> + Send;
    /// Stops the probe core; idempotent.
    fn stop(&mut self) -> impl std::future::Future<Output = ()> + Send;
}

/// Runs the probes against the started core.
pub trait ProbeRunner {
    fn run(
        &self,
        endpoints: &[ProbeEndpoint],
        limits: ProbeLimits,
    ) -> impl std::future::Future<Output = Vec<CandidateResult>> + Send;
}

/// Production runner: [`proxy_probe::run_probe`] against the canonical targets.
pub struct ReqwestRunner;

impl ProbeRunner for ReqwestRunner {
    async fn run(&self, endpoints: &[ProbeEndpoint], limits: ProbeLimits) -> Vec<CandidateResult> {
        proxy_probe::run_probe(endpoints, PROBE_TARGETS, limits).await
    }
}

/// Production launcher: a second `fracture-xray` child through [`XrayEngine`].
pub struct XrayLauncher {
    xray_bin: PathBuf,
    engine: Option<XrayEngine>,
}

impl XrayLauncher {
    pub fn new(xray_bin: PathBuf) -> Self {
        Self {
            xray_bin,
            engine: None,
        }
    }
}

fn probe_core_error(code: &'static str, message: impl Into<String>) -> ProxyError {
    ProxyError::new(IpcErrorKind::Engine, code, message)
}

impl ProbeLauncher for XrayLauncher {
    async fn start(&mut self, config_path: &Path, first_port: u16) -> Result<(), ProxyError> {
        let (bin, config) = (self.xray_bin.clone(), config_path.to_path_buf());
        // `XrayEngine::new` runs `xray version`, which blocks.
        let mut engine = tokio::task::spawn_blocking(move || XrayEngine::new(bin, config))
            .await
            .map_err(|_| {
                probe_core_error("connect.probe_core_worker", "Probe core worker failed")
            })?;
        engine.start().await.map_err(|error| {
            probe_core_error(
                "connect.probe_core_spawn",
                format!("Probe core did not start: {error}"),
            )
        })?;
        // Held from here on: dropping the engine (cancellation, panic) kills the child.
        let engine = self.engine.insert(engine);

        let deadline = tokio::time::Instant::now() + PROBE_CORE_LISTEN_BUDGET;
        loop {
            if !engine.is_running() {
                return Err(probe_core_error(
                    "connect.probe_core_exited",
                    "Probe core exited before listening",
                ));
            }
            if engine.is_listening(first_port).await {
                return Ok(());
            }
            if tokio::time::Instant::now() >= deadline {
                return Err(probe_core_error(
                    NOT_LISTENING_CODE,
                    "Probe core did not open its inbound in time",
                ));
            }
            tokio::time::sleep(PROBE_CORE_LISTEN_POLL).await;
        }
    }

    async fn stop(&mut self) {
        if let Some(mut engine) = self.engine.take() {
            let _ = engine.stop().await;
        }
    }
}

/// Which step produced the chosen overlay.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvePath {
    /// The stored last-good overlay still passes.
    FastPath,
    /// Chosen by the full carousel.
    Full,
    /// Every candidate failed: connect with the profile verbatim and report it.
    Exhausted,
    /// Probe infrastructure unavailable: connect with the profile verbatim.
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolution {
    pub overlay: ConnectOverlay,
    pub path: ResolvePath,
    /// Typed condition to surface next to a connected session (never silent).
    pub warning: Option<ProxyError>,
    /// The stored last-good overlay was probed and failed in this resolution.
    pub last_good_failed: bool,
}

impl Resolution {
    pub fn verbatim(path: ResolvePath, warning: Option<ProxyError>) -> Self {
        Self {
            overlay: ConnectOverlay::default(),
            path,
            warning,
            last_good_failed: false,
        }
    }
}

/// A carousel overlay together with the one profile it was verified for
/// (amend1 R2): the session builder applies it to that outbound only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveOverlay {
    pub identity: ProfileIdentity,
    pub overlay: ConnectOverlay,
}

impl ActiveOverlay {
    pub fn target(&self) -> OverlayTarget<'_> {
        OverlayTarget {
            identity: &self.identity,
            overlay: &self.overlay,
        }
    }
}

/// Selects the outbound the carousel plans for: the user-selected one when it
/// exists, else the first `proxy-*` outbound (the same preference as the builder).
pub fn pick_profile_outbound(config: &Value, selected_tag: Option<&str>) -> Option<Value> {
    let outbounds = config.get("outbounds")?.as_array()?;
    let proxy_prefix = proxy_core::protocol::vless::PROXY_SELECTOR;
    let tag_of = |o: &Value| o.get("tag").and_then(Value::as_str).map(str::to_owned);
    let proxies = || {
        outbounds
            .iter()
            .filter(|o| tag_of(o).is_some_and(|t| t.starts_with(proxy_prefix)))
    };
    selected_tag
        .and_then(|selected| proxies().find(|o| tag_of(o).as_deref() == Some(selected)))
        .or_else(|| {
            proxies().find(|o| {
                tag_of(o).is_some_and(|t| t.starts_with(&format!("{proxy_prefix}reality-")))
            })
        })
        .or_else(|| proxies().next())
        .cloned()
}

/// Lowest port a probe range may start at (above the well-known and registered ranges).
const PORT_RANGE_FLOOR: u16 = 20_000;

/// Finds `count` consecutive free loopback ports and returns the first.
///
/// The start is random rather than "whatever the OS hands out next": consecutive
/// OS-assigned ports are often adjacent to other processes' listeners, and two
/// concurrent callers must not converge on the same range.
async fn free_port_range(count: usize) -> Option<u16> {
    let span = usize::from(u16::MAX) - usize::from(PORT_RANGE_FLOOR) - count;
    for _ in 0..PORT_RANGE_ATTEMPTS {
        let offset = usize::try_from(Uuid::new_v4().as_u128() % (span as u128)).ok()?;
        let base = u16::try_from(usize::from(PORT_RANGE_FLOOR) + offset).ok()?;
        let mut held = Vec::with_capacity(count);
        for index in 0..count {
            let port = probe_port(base, u8::try_from(index).ok()?)?;
            match TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await {
                Ok(listener) => held.push(listener),
                Err(_) => break,
            }
        }
        if held.len() == count {
            return Some(base);
        }
    }
    None
}

/// A labelled candidate batch for one probe run (`stage` is a log label only).
struct ProbeStage<'a> {
    name: &'static str,
    candidates: &'a [Candidate],
}

/// One probe-core run for `stage.candidates`.
///
/// `bind_interface` pins every probe outbound to the physical NIC (tunnel mode,
/// amend1 R3). A failed launch is retried on a fresh port range (bounded) because
/// the range is only probed free, not held.
async fn probe_candidates<L: ProbeLauncher, R: ProbeRunner>(
    launcher: &mut L,
    runner: &R,
    state_dir: &Path,
    profile_outbound: &Value,
    stage: ProbeStage<'_>,
    limits: ProbeLimits,
    bind_interface: Option<&str>,
) -> Result<ProbeVerdict, ProxyError> {
    let ProbeStage {
        name: stage,
        candidates,
    } = stage;
    let mut last_error: Option<ProxyError> = None;
    let mut not_listening = 0usize;
    for _ in 0..=PROBE_LAUNCH_RETRIES {
        let first_port = free_port_range(PROBE_MAX_CANDIDATES).await.ok_or_else(|| {
            probe_core_error(
                "connect.probe_ports",
                "No free loopback ports for the probe core",
            )
        })?;
        let (user, pass) = (
            Uuid::new_v4().simple().to_string(),
            Uuid::new_v4().simple().to_string(),
        );
        let config = build_probe_config(
            profile_outbound,
            candidates,
            first_port,
            (&user, &pass),
            bind_interface,
        )
        .map_err(|error| probe_core_error("connect.probe_config", error.to_string()))?;
        // Removed on every exit, including cancellation of this future.
        let config_file = store_io::write_probe_config(state_dir, &config).await?;

        let started = launcher.start(config_file.path(), first_port).await;
        let outcome = match started {
            Ok(()) => {
                let endpoints = candidates
                    .iter()
                    .map(|c| {
                        probe_port(first_port, c.index)
                            .map(|socks_port| ProbeEndpoint {
                                index: c.index,
                                socks_port,
                                user: user.clone(),
                                pass: pass.clone(),
                            })
                            .ok_or_else(|| {
                                probe_core_error("connect.probe_ports", "Probe port overflow")
                            })
                    })
                    .collect::<Result<Vec<_>, _>>();
                match endpoints {
                    Ok(endpoints) => {
                        let results = runner.run(&endpoints, limits).await;
                        report::log_run(stage, candidates, &results, report::CAROUSEL_RULE);
                        let run_verdict = verdict(candidates, &results);
                        report::log_verdict(stage, &run_verdict);
                        Ok(run_verdict)
                    }
                    Err(error) => Err(error),
                }
            }
            Err(error) => Err(error),
        };
        // Always, including launch failure: no probe core outlives the run.
        launcher.stop().await;
        drop(config_file);
        match outcome {
            Ok(verdict) => return Ok(verdict),
            Err(error) => {
                tracing::warn!(code = %error.code, stage, "probe core launch failed");
                // A core that stayed alive but never listened is slow or wedged,
                // not a lost port race (that one exits): relaunching it repeatedly
                // would burn the whole connect budget, so it is relaunched once.
                if error.code == NOT_LISTENING_CODE {
                    not_listening += 1;
                    if not_listening > 1 {
                        return Err(error);
                    }
                }
                last_error = Some(error);
            }
        }
    }
    Err(last_error.unwrap_or_else(|| probe_core_error("connect.probe_ports", "Probe did not run")))
}

fn exhausted_error() -> ProxyError {
    ProxyError::new(
        IpcErrorKind::ConnectProbeExhausted,
        "connect.probe_exhausted",
        "No connection method passed the reachability probe; connected with the profile as-is",
    )
}

/// Decides the overlay for one connect (canon C7).
///
/// With a last-good entry and `!force_full`, only that candidate is probed
/// (fast path, 8 s). Anything else, or a failed fast path, runs the full
/// carousel. If the probe cannot run at all, the stored last-good overlay is used
/// when it was not just seen failing (amend1 R7). Does not touch the store: see
/// [`resolve_and_persist`].
pub async fn run_carousel<L: ProbeLauncher, R: ProbeRunner>(
    launcher: &mut L,
    runner: &R,
    state_dir: &Path,
    profile_outbound: &Value,
    last_good: Option<ConnectOverlay>,
    force_full: bool,
    bind_interface: Option<&str>,
) -> Resolution {
    run_carousel_scoped(
        launcher,
        runner,
        state_dir,
        profile_outbound,
        last_good,
        force_full,
        bind_interface,
        PlanScope::Full,
    )
    .await
}

/// [`run_carousel`] with a planner `scope` (fingerprint-only under a user tuning profile).
#[allow(clippy::too_many_arguments)]
pub async fn run_carousel_scoped<L: ProbeLauncher, R: ProbeRunner>(
    launcher: &mut L,
    runner: &R,
    state_dir: &Path,
    profile_outbound: &Value,
    last_good: Option<ConnectOverlay>,
    force_full: bool,
    bind_interface: Option<&str>,
    scope: PlanScope,
) -> Resolution {
    let mut last_good_failed = false;
    let mut failed_fast: Option<ConnectOverlay> = None;
    if let (Some(stored), false) = (last_good, force_full) {
        let fast: Vec<Candidate> = plan_candidates_scoped(profile_outbound, Some(&stored), scope)
            .into_iter()
            .filter(|c| c.origin == CandidateOrigin::LastGood)
            .collect();
        if !fast.is_empty() {
            match probe_candidates(
                launcher,
                runner,
                state_dir,
                profile_outbound,
                ProbeStage {
                    name: "fast",
                    candidates: &fast,
                },
                ProbeLimits::fast_path(),
                bind_interface,
            )
            .await
            {
                Ok(ProbeVerdict::Winner { overlay, .. }) => {
                    tracing::info!("connect overlay: fast path (last-good)");
                    return Resolution {
                        overlay,
                        path: ResolvePath::FastPath,
                        warning: None,
                        last_good_failed: false,
                    };
                }
                Ok(ProbeVerdict::AllFailed) => {
                    last_good_failed = true;
                    failed_fast = Some(stored);
                    tracing::info!("connect overlay: last-good failed; running full carousel");
                }
                Err(error) => return unavailable(&error, last_good),
            }
        }
    }

    // A failed fast-path overlay is not probed again (it may equal the verbatim
    // candidate, or any other planned one).
    let candidates = without_overlay(
        plan_candidates_scoped(profile_outbound, None, scope),
        failed_fast.as_ref(),
    );
    if candidates.is_empty() {
        tracing::warn!("connect overlay: no candidate left after the failed fast path");
        return Resolution {
            last_good_failed,
            ..Resolution::verbatim(ResolvePath::Exhausted, Some(exhausted_error()))
        };
    }
    match probe_candidates(
        launcher,
        runner,
        state_dir,
        profile_outbound,
        ProbeStage {
            name: "full",
            candidates: &candidates,
        },
        ProbeLimits::full(),
        bind_interface,
    )
    .await
    {
        Ok(ProbeVerdict::Winner { index, overlay }) => {
            tracing::info!(candidate = index, "connect overlay: full carousel winner");
            Resolution {
                overlay,
                path: ResolvePath::Full,
                warning: None,
                last_good_failed,
            }
        }
        Ok(ProbeVerdict::AllFailed) => {
            tracing::warn!("connect overlay: every candidate failed; using the profile as-is");
            Resolution {
                last_good_failed,
                ..Resolution::verbatim(ResolvePath::Exhausted, Some(exhausted_error()))
            }
        }
        Err(error) => {
            let usable = if last_good_failed { None } else { last_good };
            Resolution {
                last_good_failed,
                ..unavailable(&error, usable)
            }
        }
    }
}

/// Drops candidates whose overlay equals `failed` (dedupe across fast + full).
/// Candidate indices are kept: the probe port of a candidate follows its index.
fn without_overlay(candidates: Vec<Candidate>, failed: Option<&ConnectOverlay>) -> Vec<Candidate> {
    candidates
        .into_iter()
        .filter(|candidate| failed != Some(&candidate.overlay))
        .collect()
}

/// Probe infrastructure failed: keep the stored winner when there is one (R7).
fn unavailable(error: &ProxyError, last_good: Option<ConnectOverlay>) -> Resolution {
    tracing::warn!(code = %error.code, "connect carousel unavailable");
    Resolution {
        overlay: last_good.unwrap_or_default(),
        ..Resolution::verbatim(ResolvePath::Unavailable, Some(error.clone()))
    }
}

/// The resolution used when the overall deadline expires before the driver
/// answered (D3): same as an unavailable probe (R7), i.e. the stored last-good
/// overlay when there is one, else the profile verbatim, plus a typed warning.
pub async fn deadline_resolution(state_dir: &Path, identity: &ProfileIdentity) -> Resolution {
    let (store, _) = store_io::load(state_dir).await;
    let last_good = store.get(identity).map(|entry| entry.overlay);
    unavailable(
        &probe_core_error(
            "connect.resolve_deadline",
            "The connection probe did not finish in time; connected without a verified method",
        ),
        last_good,
    )
}

/// [`run_carousel`] plus the store round trip: load last-good for the profile,
/// persist the winner (or the observed failure) afterwards.
pub async fn resolve_and_persist<L: ProbeLauncher, R: ProbeRunner>(
    launcher: &mut L,
    runner: &R,
    state_dir: &Path,
    profile_outbound: &Value,
    force_full: bool,
    bind_interface: Option<&str>,
    now_unix: u64,
) -> Resolution {
    resolve_and_persist_scoped(
        launcher,
        runner,
        state_dir,
        profile_outbound,
        force_full,
        bind_interface,
        now_unix,
        PlanScope::Full,
    )
    .await
}

/// [`resolve_and_persist`] with a planner `scope`.
#[allow(clippy::too_many_arguments)]
pub async fn resolve_and_persist_scoped<L: ProbeLauncher, R: ProbeRunner>(
    launcher: &mut L,
    runner: &R,
    state_dir: &Path,
    profile_outbound: &Value,
    force_full: bool,
    bind_interface: Option<&str>,
    now_unix: u64,
    scope: PlanScope,
) -> Resolution {
    let Some(identity) = profile_identity(profile_outbound) else {
        return Resolution::verbatim(ResolvePath::Unavailable, None);
    };
    let (mut store, writable) = store_io::load(state_dir).await;
    let last_good = store.get(&identity).map(|entry| entry.overlay);
    let resolution = run_carousel_scoped(
        launcher,
        runner,
        state_dir,
        profile_outbound,
        last_good,
        force_full,
        bind_interface,
        scope,
    )
    .await;
    match resolution.path {
        ResolvePath::FastPath | ResolvePath::Full => {
            store.upsert_ok(identity, resolution.overlay, now_unix);
        }
        ResolvePath::Exhausted => store.mark_failed(&identity),
        ResolvePath::Unavailable if resolution.last_good_failed => store.mark_failed(&identity),
        ResolvePath::Unavailable => return resolution,
    }
    if !writable {
        // A store from a newer version stays untouched.
        return resolution;
    }
    if let Err(error) = store_io::save(state_dir, &store).await {
        tracing::warn!(code = %error.code, "connect overlay store not saved");
    }
    resolution
}

/// Everything one carousel resolution needs, owned (the actor holds no borrow
/// while it runs).
pub struct DriverRequest {
    pub state_dir: PathBuf,
    pub xray_bin: PathBuf,
    pub outbound: Value,
    pub force_full: bool,
    /// Fingerprint-only when the user chose a transport tuning profile.
    pub scope: PlanScope,
    /// Physical interface the probe egresses on (tunnel mode, amend1 R3).
    pub bind_interface: Option<String>,
    pub now_unix: u64,
}

/// Object-safe entry the actor calls; replaceable so actor tests need no xray or network.
pub trait CarouselDriver: Send + Sync {
    fn resolve(
        &self,
        request: DriverRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Resolution> + Send>>;
}

/// Production driver: second `fracture-xray` child + `proxy_probe` runner.
pub struct ProductionDriver;

impl CarouselDriver for ProductionDriver {
    fn resolve(
        &self,
        request: DriverRequest,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Resolution> + Send>> {
        Box::pin(async move {
            let mut launcher = XrayLauncher::new(request.xray_bin);
            resolve_and_persist_scoped(
                &mut launcher,
                &ReqwestRunner,
                &request.state_dir,
                &request.outbound,
                request.force_full,
                request.bind_interface.as_deref(),
                request.now_unix,
                request.scope,
            )
            .await
        })
    }
}
