//! Per-candidate relay budget planning and isolated prepare/egress sequencing.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use proxy_core::relay::ProviderTimingPolicy;
use proxy_core::ProxyError;
use tokio::time::{timeout_at, Instant};

use crate::runtime::relay::SidecarError;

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

pub(super) async fn verify_relay_egress<LossFut, ListenFut, VerifyFut, VerifyFn, V>(
    listen_deadline: Instant,
    candidate_deadline: Instant,
    egress_probe_timeout: Duration,
    relay_loss: LossFut,
    wait_listener: ListenFut,
    verify: VerifyFn,
) -> Result<V, ProxyError>
where
    LossFut: Future<Output = SidecarError>,
    ListenFut: Future<Output = bool>,
    VerifyFn: FnOnce(Instant) -> VerifyFut,
    VerifyFut: Future<Output = Result<V, ProxyError>>,
{
    verify_relay_egress_with_clock(
        listen_deadline,
        candidate_deadline,
        egress_probe_timeout,
        Instant::now,
        relay_loss,
        wait_listener,
        verify,
    )
    .await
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
