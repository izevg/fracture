//! Per-candidate relay budget planning and isolated prepare/egress sequencing.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::time::Duration;

use proxy_core::relay::{
    BindingV1, PreparedBinding, ProviderTimingPolicy, RelayProvider, SessionResource,
};
use proxy_core::{IpcErrorKind, ProxyError};
use tokio::time::{timeout_at, Instant};

use crate::runtime::relay::{probe, SessionKey, SidecarError};
use crate::subscription::fetch::cancelled_error;

use super::relay_error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct CandidateDeadlines {
    pub(super) candidate_deadline: Instant,
    pub(super) prepare_deadline: Instant,
    pub(super) egress_probe_timeout: Duration,
}

pub(super) enum CandidateOutcome {
    Connected,
    Failed(ProxyError),
    Fatal(ProxyError),
    Skip,
}

pub(super) enum PrepareStageError<B> {
    Binding(ProxyError),
    Sidecar { binding: B, error: SidecarError },
    Cancelled(Option<B>),
}

pub(super) fn plan_candidate_deadlines(
    now: Instant,
    global_deadline: Instant,
    timing: ProviderTimingPolicy,
    remaining_candidates: usize,
) -> Option<CandidateDeadlines> {
    if remaining_candidates == 0 || now >= global_deadline {
        return None;
    }
    let remaining_global = global_deadline.saturating_duration_since(now);
    if remaining_global.is_zero() {
        return None;
    }
    let divisor = u32::try_from(remaining_candidates).unwrap_or(u32::MAX);
    let fair_share = remaining_global / divisor;
    let provider_budget = Duration::from_secs(timing.connect_budget_secs);
    let candidate_budget = remaining_global.min(provider_budget).min(fair_share);
    if candidate_budget.is_zero() {
        return None;
    }

    let egress_probe_timeout = Duration::from_millis(timing.egress_probe_timeout_ms);
    let reserved_egress = egress_probe_timeout.min(candidate_budget / 2);
    let max_prepare = candidate_budget.saturating_sub(reserved_egress);
    let prepare_budget = Duration::from_millis(timing.prepare_budget_ms).min(max_prepare);

    Some(CandidateDeadlines {
        candidate_deadline: now + candidate_budget,
        prepare_deadline: now + prepare_budget,
        egress_probe_timeout,
    })
}

/// Applies the single shared `deadlines.prepare_deadline` to both binding
/// credential issuance and sidecar startup using an injectable timeout boundary.
pub(super) async fn run_prepare_stage_with_timeout<
    TimeoutFn,
    TimeoutFut,
    BindFut,
    SidecarFn,
    SidecarFut,
    B,
    R,
>(
    deadlines: CandidateDeadlines,
    apply_timeout: TimeoutFn,
    prepare_binding: BindFut,
    prepare_sidecar: SidecarFn,
) -> Result<(B, R), PrepareStageError<B>>
where
    BindFut: Future<Output = Option<Result<B, ProxyError>>>,
    TimeoutFn: FnOnce(Instant, BindFut) -> TimeoutFut,
    TimeoutFut: Future<Output = Result<Option<Result<B, ProxyError>>, ()>>,
    SidecarFn: FnOnce(B, Instant) -> SidecarFut,
    SidecarFut: Future<Output = (B, Option<Result<R, SidecarError>>)>,
{
    let binding_result = apply_timeout(deadlines.prepare_deadline, prepare_binding)
        .await
        .unwrap_or_else(|()| Some(Err(relay_error(SidecarError::Deadline))));
    let Some(binding_result) = binding_result else {
        return Err(PrepareStageError::Cancelled(None));
    };
    let binding = binding_result.map_err(PrepareStageError::Binding)?;
    let (binding, sidecar_result) = prepare_sidecar(binding, deadlines.prepare_deadline).await;
    let Some(sidecar_result) = sidecar_result else {
        return Err(PrepareStageError::Cancelled(Some(binding)));
    };
    match sidecar_result {
        Ok(relay) => Ok((binding, relay)),
        Err(error) => Err(PrepareStageError::Sidecar { binding, error }),
    }
}

fn record_prepare_failure(binding_id: &str, code: &str, started_at: Instant) {
    let prep = u32::try_from(started_at.elapsed().as_millis()).ok();
    crate::telemetry::paths::record_probe_failure(
        binding_id,
        code,
        prep,
        chrono::Utc::now().timestamp_millis(),
    );
}

pub(super) struct PrepareStageContext<'a> {
    pub(super) executable: &'a Path,
    pub(super) session: SessionKey,
    pub(super) binding_id: &'a str,
    pub(super) deadlines: CandidateDeadlines,
    pub(super) started_at: Instant,
}

pub(super) async fn prepare_candidate_stage<
    TimeoutFn,
    TimeoutFut,
    BindFut,
    SidecarFn,
    SidecarFut,
    R,
>(
    ctx: PrepareStageContext<'_>,
    apply_timeout: TimeoutFn,
    prepare_binding: BindFut,
    prepare_sidecar: SidecarFn,
) -> Result<(R, Option<Box<dyn SessionResource>>), CandidateOutcome>
where
    BindFut: Future<Output = Option<Result<PreparedBinding, ProxyError>>>,
    TimeoutFn: FnOnce(Instant, BindFut) -> TimeoutFut,
    TimeoutFut: Future<Output = Result<Option<Result<PreparedBinding, ProxyError>>, ()>>,
    SidecarFn: FnOnce(PathBuf, BindingV1, SessionKey, Instant) -> SidecarFut,
    SidecarFut: Future<Output = Option<Result<R, SidecarError>>>,
{
    let executable = ctx.executable.to_path_buf();
    let session = ctx.session;
    let stage = run_prepare_stage_with_timeout(
        ctx.deadlines,
        apply_timeout,
        prepare_binding,
        |prepared_binding, prepare_deadline| async move {
            let result = prepare_sidecar(
                executable,
                prepared_binding.binding.clone(),
                session,
                prepare_deadline,
            )
            .await;
            (prepared_binding, result)
        },
    )
    .await;
    match stage {
        Ok((prepared_binding, relay)) => Ok((relay, prepared_binding.resource)),
        Err(PrepareStageError::Binding(error)) => {
            record_prepare_failure(ctx.binding_id, &error.code, ctx.started_at);
            Err(CandidateOutcome::Failed(error))
        }
        Err(PrepareStageError::Sidecar { binding, error }) => {
            crate::relay_auth::release_session_resource(binding.resource).await;
            record_prepare_failure(ctx.binding_id, "relay.prepare_failed", ctx.started_at);
            Err(CandidateOutcome::Failed(relay_error(error)))
        }
        Err(PrepareStageError::Cancelled(binding)) => {
            if let Some(binding) = binding {
                crate::relay_auth::release_session_resource(binding.resource).await;
            }
            Err(CandidateOutcome::Fatal(cancelled_error()))
        }
    }
}

/// Waits for the local Xray listener under `listen_deadline`, then starts the
/// egress probe clock clamped to `candidate_deadline`, while keeping relay loss
/// active across both phases.
pub(super) async fn verify_relay_egress_with_clock<
    LossFut,
    ListenFut,
    VerifyFut,
    VerifyFn,
    NowFn,
    V,
>(
    listen_deadline: Instant,
    candidate_deadline: Instant,
    egress_probe_timeout: Duration,
    now: NowFn,
    relay_loss: LossFut,
    wait_listener: ListenFut,
    verify: VerifyFn,
) -> Result<V, ProxyError>
where
    NowFn: Fn() -> Instant,
    LossFut: Future<Output = SidecarError>,
    ListenFut: Future<Output = bool>,
    VerifyFn: FnOnce(Instant) -> VerifyFut,
    VerifyFut: Future<Output = Result<V, ProxyError>>,
{
    let check = async {
        let listening = timeout_at(listen_deadline, wait_listener)
            .await
            .unwrap_or(false);
        if !listening {
            return Err(relay_error(SidecarError::Deadline));
        }
        let egress_deadline = candidate_deadline.min(now() + egress_probe_timeout);
        timeout_at(egress_deadline, verify(egress_deadline))
            .await
            .unwrap_or_else(|_| Err(relay_error(SidecarError::Deadline)))
    };
    tokio::select! {
        biased;
        error = relay_loss => Err(relay_error(error)),
        result = check => result,
    }
}

pub(super) struct VerifyAttachTiming<NowFn> {
    pub(super) listen_deadline: Instant,
    pub(super) candidate_deadline: Instant,
    pub(super) egress_probe_timeout: Duration,
    pub(super) now: NowFn,
}

pub(super) async fn finalize_verify_outcome<
    R,
    OnAttach,
    OnTeardown,
    OnTeardownFut,
    OnStopXray,
    OnStopXrayFut,
>(
    outcome: Option<Result<(), ProxyError>>,
    relay_state: R,
    on_attach: OnAttach,
    on_teardown: OnTeardown,
    on_stop_xray: OnStopXray,
) -> CandidateOutcome
where
    OnAttach: FnOnce(R),
    OnTeardown: FnOnce(R) -> OnTeardownFut,
    OnTeardownFut: Future<Output = ()>,
    OnStopXray: FnOnce() -> OnStopXrayFut,
    OnStopXrayFut: Future<Output = Result<(), ProxyError>>,
{
    match outcome {
        Some(Ok(())) => {
            on_attach(relay_state);
            CandidateOutcome::Connected
        }
        Some(Err(error)) => {
            on_teardown(relay_state).await;
            if let Err(stop_err) = on_stop_xray().await {
                return CandidateOutcome::Fatal(stop_err);
            }
            CandidateOutcome::Failed(error)
        }
        None => {
            on_teardown(relay_state).await;
            let _ = on_stop_xray().await;
            CandidateOutcome::Fatal(crate::subscription::fetch::cancelled_error())
        }
    }
}

pub(super) async fn try_candidates_with_budgets_at<S, C, NowFn, AttemptFn>(
    state: &mut S,
    candidates: Vec<C>,
    global_deadline: Instant,
    now: NowFn,
    timing_of: impl Fn(&C) -> ProviderTimingPolicy,
    mut attempt: AttemptFn,
) -> Result<bool, ProxyError>
where
    NowFn: Fn() -> Instant,
    AttemptFn: for<'a> FnMut(
        &'a mut S,
        C,
        CandidateDeadlines,
    ) -> Pin<Box<dyn Future<Output = CandidateOutcome> + Send + 'a>>,
{
    let total_candidates = candidates.len();
    let mut last_error = None;
    for (index, candidate) in candidates.into_iter().enumerate() {
        let timing = timing_of(&candidate);
        let Some(deadlines) = plan_candidate_deadlines(
            now(),
            global_deadline,
            timing,
            total_candidates.saturating_sub(index),
        ) else {
            break;
        };
        match attempt(state, candidate, deadlines).await {
            CandidateOutcome::Connected => return Ok(true),
            CandidateOutcome::Failed(error) => last_error = Some(error),
            CandidateOutcome::Fatal(error) => return Err(error),
            CandidateOutcome::Skip => {}
        }
    }
    last_error.map_or(Ok(false), Err)
}

pub(super) async fn run_relay_egress_probe(
    engine: &crate::runtime::engine::XrayEngine,
    port: u16,
    provider: RelayProvider,
    binding_id: &str,
    prepare_ms: Option<u32>,
    egress_deadline: Instant,
) -> Result<(), ProxyError> {
    let (passed, maybe_result) = probe::verify(port, provider, egress_deadline).await;
    let now_ms = chrono::Utc::now().timestamp_millis();
    if let Some(ref probe_result) = maybe_result {
        crate::telemetry::paths::record_probe_result(binding_id, probe_result, prepare_ms, now_ms);
    }
    if passed && engine.is_running() {
        return Ok(());
    }
    Err(ProxyError::new(
        IpcErrorKind::EgressUnreachable,
        "relay.egress_unverified",
        "The relay could not complete the Xray traffic check",
    ))
}

pub(super) async fn try_candidates_with_budgets<S, C, AttemptFn>(
    state: &mut S,
    candidates: Vec<C>,
    global_deadline: Instant,
    timing_of: impl Fn(&C) -> ProviderTimingPolicy,
    attempt: AttemptFn,
) -> Result<bool, ProxyError>
where
    AttemptFn: for<'a> FnMut(
        &'a mut S,
        C,
        CandidateDeadlines,
    ) -> Pin<Box<dyn Future<Output = CandidateOutcome> + Send + 'a>>,
{
    try_candidates_with_budgets_at(
        state,
        candidates,
        global_deadline,
        Instant::now,
        timing_of,
        attempt,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    const VK_TIMING: ProviderTimingPolicy = ProviderTimingPolicy {
        connect_budget_secs: 35,
        prepare_budget_ms: 15_000,
        egress_probe_timeout_ms: 20_000,
        use_serial_bulk_probe: true,
    };

    #[test]
    fn plan_candidate_deadlines_caps_prepare_budget_below_candidate_deadline() {
        let now = Instant::now();
        let deadlines = plan_candidate_deadlines(now, now + Duration::from_secs(75), VK_TIMING, 1)
            .expect("valid budget should plan deadlines");
        assert_eq!(deadlines.candidate_deadline, now + Duration::from_secs(35));
        assert_eq!(deadlines.prepare_deadline, now + Duration::from_secs(15));
        assert_eq!(deadlines.egress_probe_timeout, Duration::from_secs(20));
    }

    #[test]
    fn plan_candidate_deadlines_returns_none_when_global_deadline_expired() {
        let now = Instant::now();
        assert_eq!(plan_candidate_deadlines(now, now, VK_TIMING, 1), None);
    }

    #[test]
    fn plan_candidate_deadlines_returns_none_when_no_candidates_remain() {
        let now = Instant::now();
        assert_eq!(
            plan_candidate_deadlines(now, now + Duration::from_secs(75), VK_TIMING, 0),
            None
        );
    }

    #[test]
    fn plan_candidate_deadlines_clamps_short_global_window_and_reserves_egress_headroom() {
        let now = Instant::now();
        let deadlines = plan_candidate_deadlines(now, now + Duration::from_secs(10), VK_TIMING, 1)
            .expect("short positive window should plan deadlines");
        assert_eq!(deadlines.candidate_deadline, now + Duration::from_secs(10));
        assert_eq!(deadlines.prepare_deadline, now + Duration::from_secs(5));
    }

    #[test]
    fn plan_candidate_deadlines_preserves_egress_headroom_and_later_candidate_budget() {
        let now = Instant::now();
        let global_deadline = now + Duration::from_secs(75);
        let timing = ProviderTimingPolicy {
            connect_budget_secs: 65,
            prepare_budget_ms: 30_000,
            egress_probe_timeout_ms: 25_000,
            use_serial_bulk_probe: false,
        };
        let deadlines = plan_candidate_deadlines(now, global_deadline, timing, 2)
            .expect("multi-candidate budget should plan deadlines");
        assert_eq!(
            deadlines.candidate_deadline,
            now + Duration::from_millis(37_500)
        );
        assert_eq!(
            deadlines.prepare_deadline,
            now + Duration::from_millis(18_750)
        );
        assert!(deadlines.candidate_deadline < global_deadline);
        assert!(deadlines.prepare_deadline < deadlines.candidate_deadline);
    }
}
