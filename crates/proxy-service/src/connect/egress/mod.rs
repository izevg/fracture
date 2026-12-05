//! Egress gate: proof that the session's own inbound reaches the internet before
//! the OS proxy is applied (canon.tunnel-proxy-dead D5).
//!
//! The check runs the probe targets once through the running session inbound,
//! within the fast-path budget. The rule is the session-proof one
//! ([`session_egress_proven`]: the full bulk body, or at least 2 small targets),
//! not the strict carousel ranking rule: a working session must not be refused
//! because one filtered small target timed out. The probe I/O stays in `proxy-probe`.

use std::future::Future;
use std::pin::Pin;

use proxy_core::xray::connect::{
    session_egress_proven, Candidate, CandidateOrigin, CandidateResult, ConnectOverlay,
    PROBE_TARGETS,
};
use proxy_probe::{ProbeEndpoint, ProbeLimits};

use crate::connect::report;

/// Result of one gate run: the verdict plus the redacted per-candidate lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EgressOutcome {
    pub passed: bool,
    /// `proxy_probe::summarize` lines (no URL, host or credential).
    pub summary: Vec<String>,
}

impl EgressOutcome {
    #[must_use]
    pub fn pass() -> Self {
        Self {
            passed: true,
            summary: Vec::new(),
        }
    }

    #[must_use]
    pub fn fail(summary: Vec<String>) -> Self {
        Self {
            passed: false,
            summary,
        }
    }
}

/// Object-safe so actor tests can replace the network.
pub trait EgressGate: Send + Sync {
    /// Probes through `127.0.0.1:<port>` and reports whether it passed.
    fn check(&self, port: u16) -> Pin<Box<dyn Future<Output = EgressOutcome> + Send>>;
}

/// Production gate: [`proxy_probe::run_probe`] against the canonical targets.
pub struct ProbeEgressGate;

impl EgressGate for ProbeEgressGate {
    fn check(&self, port: u16) -> Pin<Box<dyn Future<Output = EgressOutcome> + Send>> {
        Box::pin(async move {
            let endpoint = ProbeEndpoint::open(0, port);
            let results = proxy_probe::run_probe(
                std::slice::from_ref(&endpoint),
                PROBE_TARGETS,
                ProbeLimits::fast_path(),
            )
            .await;
            let session = session_candidate();
            let summary = report::log_run(
                "egress_gate",
                std::slice::from_ref(&session),
                &results,
                report::SESSION_EGRESS_RULE,
            )
            .into_iter()
            .map(|(line, _)| line)
            .collect();
            let passed = egress_passes(&results);
            if let Some(first) = results.first() {
                crate::telemetry::paths::record_probe_result(
                    crate::telemetry::paths::DIRECT_PATH_ID,
                    first,
                    None,
                    chrono::Utc::now().timestamp_millis(),
                );
            }
            EgressOutcome { passed, summary }
        })
    }
}

/// Gate rule for the single session candidate (index 0); no result fails.
#[must_use]
pub fn egress_passes(results: &[CandidateResult]) -> bool {
    results
        .iter()
        .find(|result| result.index == 0)
        .is_some_and(session_egress_proven)
}

fn session_candidate() -> Candidate {
    Candidate {
        index: 0,
        overlay: ConnectOverlay::default(),
        origin: CandidateOrigin::Profile,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::xray::connect::TargetResult;

    fn target(url: &str, ok: bool, bytes: u64) -> TargetResult {
        TargetResult {
            url: url.into(),
            ok,
            status: ok.then_some(200),
            bytes,
            elapsed_ms: 1,
            transfer_ms: None,
            error_kind: None,
        }
    }

    fn run(ok: bool) -> Vec<CandidateResult> {
        vec![CandidateResult {
            index: 0,
            targets: PROBE_TARGETS
                .iter()
                .map(|t| target(t.url, ok, t.min_bytes.unwrap_or(0)))
                .collect(),
        }]
    }

    #[test]
    fn all_targets_ok_passes() {
        assert!(egress_passes(&run(true)));
    }

    #[test]
    fn complete_bulk_passes_even_when_small_targets_timed_out() {
        let mut results = run(true);
        for t in results[0].targets.iter_mut().take(2) {
            t.ok = false;
            t.status = None;
            t.bytes = 0;
            t.error_kind = Some(proxy_core::xray::connect::ProbeErrorKind::ReadTimeout);
        }
        assert!(egress_passes(&results));
    }

    #[test]
    fn frozen_bulk_with_one_small_target_does_not_pass() {
        let mut results = run(false);
        results[0].targets[0] = target(PROBE_TARGETS[0].url, true, 0);
        results[0].targets[3].bytes = 16_384;
        assert!(!egress_passes(&results));
    }

    #[test]
    fn all_targets_failed_or_missing_does_not_pass() {
        assert!(!egress_passes(&run(false)));
        assert!(!egress_passes(&[]));
    }
}
