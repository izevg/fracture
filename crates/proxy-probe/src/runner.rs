//! Candidate scheduling: bounded concurrency, per-candidate and whole-run deadlines.

use std::sync::Arc;
use std::time::Duration;

use proxy_core::consts::net::PROBE_URL_GSTATIC_204;
use proxy_core::consts::service::TELEMOST_PROBE_TARGET_BUDGET_MS;
use proxy_core::xray::connect::{
    session_egress_proven, CandidateResult, ProbeTarget, TargetResult, PROBE_TARGETS,
};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::target::{build_client, client_failure, probe_target, timed_out};
use crate::{ProbeEndpoint, ProbeLimits};

const SERIAL_TARGET_BUDGET: Duration =
    Duration::from_millis(TELEMOST_PROBE_TARGET_BUDGET_MS as u64);
const CLEANUP_MARGIN: Duration = Duration::from_millis(250);

fn serial_probe_budget(deadline: Instant, now: Instant) -> Duration {
    deadline
        .saturating_duration_since(now)
        .saturating_sub(CLEANUP_MARGIN)
        .min(SERIAL_TARGET_BUDGET)
}

/// Proves egress over one newly negotiated session, pacing TLS handshakes for shared media links.
pub async fn run_serial_session_probe(
    endpoint: &ProbeEndpoint,
    deadline: Instant,
) -> CandidateResult {
    let preferred = |target: &&ProbeTarget| target.url == PROBE_URL_GSTATIC_204;
    let targets = PROBE_TARGETS
        .iter()
        .filter(preferred)
        .chain(PROBE_TARGETS.iter().filter(|target| !preferred(target)));
    let mut result = CandidateResult {
        index: endpoint.index,
        targets: Vec::new(),
    };
    for target in targets {
        let budget = serial_probe_budget(deadline, Instant::now());
        if budget.is_zero() {
            break;
        }
        // Let the request deadline return its own failure and any bytes read.
        let outcome = match build_client(endpoint, budget) {
            Ok(client) => probe_target(&client, target).await,
            Err(_) => client_failure(target),
        };
        result.targets.push(outcome);
        if session_egress_proven(&result) {
            break;
        }
    }
    result
}

/// Probes every endpoint against every target.
///
/// Returns one [`CandidateResult`] per endpoint, in endpoint order. A candidate
/// that does not finish inside the per-candidate timeout or the run budget keeps
/// the targets that did finish and fails the rest, so the verdict can never see a
/// pass that was not observed.
pub async fn run_probe(
    endpoints: &[ProbeEndpoint],
    targets: &[ProbeTarget],
    limits: ProbeLimits,
) -> Vec<CandidateResult> {
    let permits = Arc::new(Semaphore::new(limits.concurrency.max(1)));
    let deadline = Instant::now() + limits.run_budget;
    let mut tasks: JoinSet<CandidateResult> = JoinSet::new();
    for endpoint in endpoints {
        let endpoint = endpoint.clone();
        let targets = targets.to_vec();
        let permits = Arc::clone(&permits);
        tasks.spawn(async move {
            let Ok(_permit) = permits.acquire_owned().await else {
                return unfinished(endpoint.index, &targets);
            };
            probe_candidate(&endpoint, &targets, limits).await
        });
    }

    let mut results: Vec<CandidateResult> = Vec::with_capacity(endpoints.len());
    loop {
        match tokio::time::timeout_at(deadline, tasks.join_next()).await {
            Ok(Some(Ok(result))) => results.push(result),
            Ok(Some(Err(error))) => tracing::warn!(%error, "probe candidate task failed"),
            Ok(None) => break,
            Err(_) => {
                tracing::warn!("probe run budget exhausted");
                tasks.abort_all();
                break;
            }
        }
    }
    for endpoint in endpoints {
        if !results.iter().any(|r| r.index == endpoint.index) {
            results.push(unfinished(endpoint.index, targets));
        }
    }
    results.sort_by_key(|r| r.index);
    results
}

fn unfinished(index: u8, targets: &[ProbeTarget]) -> CandidateResult {
    CandidateResult {
        index,
        targets: targets.iter().map(timed_out).collect(),
    }
}

async fn probe_candidate(
    endpoint: &ProbeEndpoint,
    targets: &[ProbeTarget],
    limits: ProbeLimits,
) -> CandidateResult {
    let client = match build_client(endpoint, limits.target_timeout) {
        Ok(client) => client,
        Err(error) => {
            tracing::warn!(%error, index = endpoint.index, "probe client unavailable");
            return CandidateResult {
                index: endpoint.index,
                targets: targets.iter().map(client_failure).collect(),
            };
        }
    };
    let mut set: JoinSet<(usize, TargetResult)> = JoinSet::new();
    for (position, target) in targets.iter().enumerate() {
        let client = client.clone();
        let target = *target;
        set.spawn(async move { (position, probe_target(&client, &target).await) });
    }

    let deadline = Instant::now() + limits.candidate_timeout;
    let mut done: Vec<Option<TargetResult>> = vec![None; targets.len()];
    while let Ok(Some(joined)) = tokio::time::timeout_at(deadline, set.join_next()).await {
        if let Ok((position, result)) = joined {
            done[position] = Some(result);
        }
    }
    set.abort_all();
    CandidateResult {
        index: endpoint.index,
        targets: done
            .into_iter()
            .zip(targets)
            .map(|(result, target)| result.unwrap_or_else(|| timed_out(target)))
            .collect(),
    }
}

#[cfg(test)]
mod serial_budget_tests {
    use super::*;

    #[test]
    fn allows_cold_sfu_https_within_the_remaining_session_budget() {
        let now = Instant::now();

        let full = serial_probe_budget(now + Duration::from_secs(40), now);
        let limited = serial_probe_budget(now + Duration::from_secs(19), now);
        let expired = serial_probe_budget(now, now);

        assert_eq!(full, Duration::from_secs(24));
        assert_eq!(limited, Duration::from_millis(18_750));
        assert!(expired.is_zero());
    }

    #[tokio::test]
    async fn serial_probe_reports_elapsed_time_when_socks_never_answers() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind SOCKS listener");
        let endpoint = ProbeEndpoint::open(0, listener.local_addr().unwrap().port());
        let deadline = Instant::now() + Duration::from_millis(550);

        let result = run_serial_session_probe(&endpoint, deadline).await;

        let target = &result.targets[0];
        assert!(!target.ok);
        assert!(
            target.elapsed_ms >= 250,
            "target result lost its timing: {target:?}"
        );
    }
}
