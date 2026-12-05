//! Redacted per-candidate diagnostics for carousel and egress-gate runs
//! (canon.product-r2 N2/N3). Only [`proxy_probe::summarize`] lines are logged:
//! candidate index, outcome kind, status, timing and byte counts, never a host,
//! credential, path or URL.

use proxy_core::xray::connect::{
    candidate_passes, session_egress_proven, Candidate, CandidateResult, ProbeVerdict,
};

/// Pass rule applied to one probe result when logging.
pub type PassRule = fn(&CandidateResult) -> bool;

/// Strict candidate-ranking rule (carousel stages).
pub const CAROUSEL_RULE: PassRule = candidate_passes;
/// Session-egress rule (egress gate): same rule the gate decision uses.
pub const SESSION_EGRESS_RULE: PassRule = session_egress_proven;

/// Whether `result` passes `rule`; a result with no matching candidate fails.
fn result_passes(candidates: &[Candidate], result: &CandidateResult, rule: PassRule) -> bool {
    candidates
        .iter()
        .any(|candidate| candidate.index == result.index)
        && rule(result)
}

/// Logs one line per result (info on PASS, warn on fail) and returns
/// `(line, passed)` pairs. `rule` must be the rule the caller's decision uses,
/// so the log never disagrees with the outcome.
///
/// `candidates` are the ones the run was built from; a result with no matching
/// candidate counts as failed.
pub fn log_run(
    stage: &str,
    candidates: &[Candidate],
    results: &[CandidateResult],
    rule: PassRule,
) -> Vec<(String, bool)> {
    let mut lines = Vec::with_capacity(results.len());
    for result in results {
        let line = proxy_probe::summarize(result);
        let passed = result_passes(candidates, result, rule);
        if passed {
            tracing::info!(stage, pass = true, "{line}");
        } else {
            tracing::warn!(stage, pass = false, "{line}");
        }
        lines.push((line, passed));
    }
    if results.is_empty() {
        tracing::warn!(stage, "probe run returned no candidate results");
    }
    lines
}

/// One verdict line per run: `winner` index or `all_failed`.
pub fn log_verdict(stage: &str, verdict: &ProbeVerdict) {
    match verdict {
        ProbeVerdict::Winner { index, .. } => {
            tracing::info!(stage, winner = *index, "connect verdict: winner");
        }
        ProbeVerdict::AllFailed => tracing::warn!(stage, "connect verdict: all candidates failed"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::xray::connect::{CandidateOrigin, ConnectOverlay, TargetResult};

    fn candidate(index: u8) -> Candidate {
        Candidate {
            index,
            overlay: ConnectOverlay::default(),
            origin: CandidateOrigin::Profile,
        }
    }

    #[test]
    fn one_redacted_line_per_result() {
        let results = vec![
            CandidateResult {
                index: 0,
                targets: vec![TargetResult {
                    url: "https://secret.example/p".into(),
                    ok: false,
                    status: None,
                    bytes: 0,
                    elapsed_ms: 6000,
                    transfer_ms: None,
                    error_kind: Some(proxy_core::xray::connect::ProbeErrorKind::ReadTimeout),
                }],
            },
            CandidateResult {
                index: 1,
                targets: vec![],
            },
        ];
        let lines = log_run(
            "full",
            &[candidate(0), candidate(1)],
            &results,
            CAROUSEL_RULE,
        );
        assert_eq!(lines.len(), 2);
        assert!(lines[0].0.starts_with("cand=0 "));
        assert!(lines
            .iter()
            .all(|(l, _)| !l.contains("secret") && !l.contains("://")));
    }

    #[test]
    fn session_egress_rule_passes_bulk_only_but_carousel_rule_does_not() {
        use proxy_core::consts::net::PROBE_URL_BULK_256K;
        let bulk_only = CandidateResult {
            index: 0,
            targets: vec![TargetResult {
                url: PROBE_URL_BULK_256K.into(),
                ok: true,
                status: Some(200),
                bytes: 262_144,
                elapsed_ms: 900,
                transfer_ms: None,
                error_kind: None,
            }],
        };
        let cands = [candidate(0)];
        let session = log_run(
            "egress_gate",
            &cands,
            std::slice::from_ref(&bulk_only),
            SESSION_EGRESS_RULE,
        );
        assert!(session[0].1, "bulk-only passes the session rule");
        let strict = log_run(
            "full",
            &cands,
            std::slice::from_ref(&bulk_only),
            CAROUSEL_RULE,
        );
        assert!(!strict[0].1, "carousel rule stays strict");
        // Unknown candidate index never passes.
        assert!(!result_passes(&[], &bulk_only, SESSION_EGRESS_RULE));
    }
}
