//! Candidate scheduling: bounded concurrency, per-candidate and whole-run deadlines.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use proxy_core::consts::net::{
    PROBE_BULK_BENCHMARK_BYTES, PROBE_BULK_MIN_BYTES, PROBE_URL_BULK_256K, PROBE_URL_BULK_4M,
    PROBE_URL_GSTATIC_204,
};
use proxy_core::consts::service::TELEMOST_PROBE_TARGET_BUDGET_MS;
use proxy_core::xray::connect::{
    session_egress_proven, CandidateResult, ProbeTarget, ProbeTargetKind, TargetResult,
    PROBE_TARGETS,
};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::target::{build_client, client_failure, probe_bulk_sustained, probe_target, timed_out};
use crate::{ProbeEndpoint, ProbeLimits};

const SERIAL_TARGET_BUDGET: Duration =
    Duration::from_millis(TELEMOST_PROBE_TARGET_BUDGET_MS as u64);
const CLEANUP_MARGIN: Duration = Duration::from_millis(250);
const FAST_BULK_THRESHOLD_MS: u32 = 2_500;
const SUSTAINED_REQUEST_BUDGET: Duration = Duration::from_secs(5);
const SUSTAINED_STREAM_BUDGET: Duration = Duration::from_millis(3_500);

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

/// Benchmarks latency and bulk throughput serially, with a sustained download
/// when the 256 KiB sample is fast and the session budget permits.
pub async fn run_serial_benchmark_probe(
    endpoint: &ProbeEndpoint,
    deadline: Instant,
) -> CandidateResult {
    let mut small_targets: Vec<&ProbeTarget> = Vec::new();
    let mut bulk_target: Option<&ProbeTarget> = None;
    for target in PROBE_TARGETS {
        if target.url == PROBE_URL_GSTATIC_204 {
            small_targets.insert(0, target);
        } else if target.kind == ProbeTargetKind::Bulk || target.url == PROBE_URL_BULK_256K {
            bulk_target = Some(target);
        } else {
            small_targets.push(target);
        }
    }

    let mut result = CandidateResult {
        index: endpoint.index,
        targets: Vec::new(),
    };

    let mut small_ok = 0usize;
    for target in small_targets {
        let budget = serial_probe_budget(deadline, Instant::now());
        if budget.is_zero() {
            break;
        }
        let outcome = match build_client(endpoint, budget) {
            Ok(client) => probe_target(&client, target).await,
            Err(_) => client_failure(target),
        };
        if outcome.ok {
            small_ok += 1;
        }
        result.targets.push(outcome);
        // Once we have two small latency samples, move straight to the bulk throughput test.
        if small_ok >= 2 {
            break;
        }
    }

    if let Some(target) = bulk_target {
        let budget = serial_probe_budget(deadline, Instant::now());
        if !budget.is_zero() {
            let mut outcome = match build_client(endpoint, budget) {
                Ok(client) => probe_target(&client, target).await,
                Err(_) => client_failure(target),
            };
            upgrade_fast_bulk_sample(&mut outcome, async {
                let remaining = serial_probe_budget(deadline, Instant::now());
                sustained_bulk_sample(endpoint, remaining).await
            })
            .await;
            result.targets.push(outcome);
        }
    }

    result
}

/// Benchmarks a Direct path for latency and sustained throughput.
///
/// Starts with the standard fast-path probe (`PROBE_TARGETS`) and, when the
/// 256 KiB bulk check finishes quickly, follows up with a time-boxed 4 MiB
/// download so fast links report real bandwidth rather than cold-TLS RTT.
pub async fn run_direct_benchmark_probe(endpoint: &ProbeEndpoint) -> CandidateResult {
    let mut result = run_probe(
        std::slice::from_ref(endpoint),
        PROBE_TARGETS,
        ProbeLimits::fast_path(),
    )
    .await
    .into_iter()
    .next()
    .unwrap_or(CandidateResult {
        index: endpoint.index,
        targets: Vec::new(),
    });

    if let Some(sample) = result
        .targets
        .iter_mut()
        .find(|t| t.url == PROBE_URL_BULK_256K)
    {
        upgrade_fast_bulk_sample(
            sample,
            sustained_bulk_sample(endpoint, SUSTAINED_REQUEST_BUDGET),
        )
        .await;
    }

    result
}

async fn upgrade_fast_bulk_sample(
    sample: &mut TargetResult,
    sustained: impl Future<Output = Option<TargetResult>>,
) {
    if sample.url == PROBE_URL_BULK_256K && sample.ok && sample.elapsed_ms < FAST_BULK_THRESHOLD_MS
    {
        if let Some(sustained) = sustained.await {
            *sample = sustained;
        }
    }
}

async fn sustained_bulk_sample(endpoint: &ProbeEndpoint, budget: Duration) -> Option<TargetResult> {
    let budget = budget.min(SUSTAINED_REQUEST_BUDGET);
    if budget.is_zero() {
        return None;
    }
    let client = build_client(endpoint, budget).ok()?;
    probe_bulk_sustained(
        &client,
        PROBE_URL_BULK_4M,
        PROBE_BULK_BENCHMARK_BYTES,
        PROBE_BULK_MIN_BYTES,
        SUSTAINED_STREAM_BUDGET,
    )
    .await
}

/// Measures a single lightweight HTTPS latency sample through a SOCKS5 inbound.
/// Returns `Some(elapsed_ms)` when the canonical 204 check succeeds, else `None`.
pub async fn probe_latency_ms(endpoint: &ProbeEndpoint, timeout: Duration) -> Option<u32> {
    let target = PROBE_TARGETS
        .iter()
        .find(|candidate| candidate.url == PROBE_URL_GSTATIC_204)
        .or_else(|| PROBE_TARGETS.first())?;
    let client = build_client(endpoint, timeout).ok()?;
    let outcome = probe_target(&client, target).await;
    if outcome.ok {
        Some(outcome.elapsed_ms.max(1))
    } else {
        None
    }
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

    fn bulk_sample(elapsed_ms: u32) -> TargetResult {
        TargetResult {
            url: PROBE_URL_BULK_256K.to_owned(),
            ok: true,
            status: Some(200),
            bytes: PROBE_BULK_MIN_BYTES,
            elapsed_ms,
            transfer_ms: Some(elapsed_ms),
            error_kind: None,
        }
    }

    #[tokio::test]
    async fn fast_bulk_sample_is_replaced_by_the_sustained_result() {
        let mut sample = bulk_sample(2_499);
        let sustained = TargetResult {
            url: PROBE_URL_BULK_4M.to_owned(),
            bytes: PROBE_BULK_BENCHMARK_BYTES,
            ..bulk_sample(3_000)
        };

        upgrade_fast_bulk_sample(&mut sample, async { Some(sustained.clone()) }).await;

        assert_eq!(sample, sustained);
    }

    #[tokio::test]
    async fn slow_or_failed_bulk_sample_skips_the_sustained_download() {
        let mut failed = bulk_sample(700);
        failed.ok = false;
        for original in [bulk_sample(2_500), failed] {
            let mut sample = original.clone();

            upgrade_fast_bulk_sample(&mut sample, async {
                panic!("started a sustained download after a slow or failed 256 KiB probe")
            })
            .await;

            assert_eq!(sample, original);
        }
    }

    #[tokio::test]
    async fn fast_bulk_sample_survives_an_inconclusive_sustained_download() {
        let original = bulk_sample(500);
        let mut sample = original.clone();

        upgrade_fast_bulk_sample(&mut sample, async { None }).await;

        assert_eq!(sample, original);
    }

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
