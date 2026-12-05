//! Probe verdict. canon.connect-carousel C5.

use std::collections::HashSet;

use crate::consts::net::{PROBE_BULK_MIN_BYTES, PROBE_URL_BULK_4M};
use crate::xray::connect::probe::{
    Candidate, CandidateResult, ProbeTargetKind, ProbeVerdict, PROBE_TARGETS,
};

/// Small targets that must succeed (in addition to the bulk one).
const MIN_SMALL_OK: usize = 2;

fn target_kind(url: &str) -> Option<(ProbeTargetKind, Option<u64>)> {
    if url == PROBE_URL_BULK_4M {
        return Some((ProbeTargetKind::Bulk, Some(PROBE_BULK_MIN_BYTES)));
    }
    PROBE_TARGETS
        .iter()
        .find(|target| target.url == url)
        .map(|target| (target.kind, target.min_bytes))
}

/// What a candidate's targets proved: the full bulk body, and how many distinct
/// small targets answered.
fn proof(result: &CandidateResult) -> (bool, usize) {
    let mut bulk_ok = false;
    let mut small_ok: HashSet<&str> = HashSet::new();
    for target in result.targets.iter().filter(|t| t.ok) {
        match target_kind(&target.url) {
            Some((ProbeTargetKind::Bulk, min_bytes)) => {
                // Re-check the byte count: a freeze after ~16 KB must never pass.
                bulk_ok |= target.bytes >= min_bytes.unwrap_or(0);
            }
            Some((ProbeTargetKind::Small, _)) => {
                small_ok.insert(target.url.as_str());
            }
            None => {}
        }
    }
    (bulk_ok, small_ok.len())
}

/// Candidate-selection PASS = the bulk target completed in full AND >= 2 distinct
/// small targets ok. Strict on purpose: it ranks alternatives against each other.
#[must_use]
pub fn candidate_passes(result: &CandidateResult) -> bool {
    let (bulk_ok, small_ok) = proof(result);
    bulk_ok && small_ok >= MIN_SMALL_OK
}

/// Session egress proof (the gate before the OS proxy is applied): there is no
/// alternative to rank, only "does traffic get out". A complete bulk download is
/// that proof on its own (it also excludes the freeze-after-16 KB DPI case), so
/// one blocked or slow small target (IP-literal hosts are filtered on some paths)
/// must not fail a working session. Without the bulk body, two small targets are
/// still enough.
#[must_use]
pub fn session_egress_proven(result: &CandidateResult) -> bool {
    let (bulk_ok, small_ok) = proof(result);
    bulk_ok || small_ok >= MIN_SMALL_OK
}

/// Winner = first PASS in planner (candidate) order. Result order and speed
/// never reorder candidates; a candidate without a result fails.
#[must_use]
pub fn verdict(candidates: &[Candidate], results: &[CandidateResult]) -> ProbeVerdict {
    candidates
        .iter()
        .find(|candidate| {
            results
                .iter()
                .find(|result| result.index == candidate.index)
                .is_some_and(candidate_passes)
        })
        .map_or(ProbeVerdict::AllFailed, |candidate| ProbeVerdict::Winner {
            index: candidate.index,
            overlay: candidate.overlay,
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::net::{
        PROBE_URL_BULK_256K, PROBE_URL_CF_TRACE, PROBE_URL_GOOGLE_DNS, PROBE_URL_GSTATIC_204,
    };
    use crate::xray::connect::overlay::ConnectOverlay;
    use crate::xray::connect::probe::{CandidateOrigin, ProbeErrorKind, TargetResult};

    fn cand(index: u8) -> Candidate {
        Candidate {
            index,
            overlay: ConnectOverlay {
                hello_fragment: index > 0,
                ..Default::default()
            },
            origin: CandidateOrigin::Supplement,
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
            error_kind: (!ok).then_some(ProbeErrorKind::ShortRead),
        }
    }

    fn result(index: u8, bulk: Option<u64>, small: [bool; 3]) -> CandidateResult {
        let urls = [
            PROBE_URL_CF_TRACE,
            PROBE_URL_GOOGLE_DNS,
            PROBE_URL_GSTATIC_204,
        ];
        let mut targets: Vec<_> = urls
            .iter()
            .zip(small)
            .map(|(url, ok)| target(url, ok, 0))
            .collect();
        if let Some(bytes) = bulk {
            targets.push(target(PROBE_URL_BULK_256K, bytes == 262_144, bytes));
        }
        CandidateResult { index, targets }
    }

    #[test]
    fn bulk_short_read_fails_even_if_all_small_ok() {
        let cands = [cand(0)];
        let res = [result(0, Some(16_384), [true; 3])];
        assert_eq!(verdict(&cands, &res), ProbeVerdict::AllFailed);
        // A runner that wrongly marks a short bulk read ok still fails.
        let mut lying = result(0, Some(16_384), [true; 3]);
        lying.targets.last_mut().unwrap().ok = true;
        assert_eq!(verdict(&cands, &[lying]), ProbeVerdict::AllFailed);
        assert_eq!(
            verdict(&cands, &[result(0, None, [true; 3])]),
            ProbeVerdict::AllFailed
        );
    }

    #[test]
    fn one_of_three_small_fails_two_of_three_passes() {
        let cands = [cand(0)];
        let one = [result(0, Some(262_144), [true, false, false])];
        assert_eq!(verdict(&cands, &one), ProbeVerdict::AllFailed);
        let two = [result(0, Some(262_144), [false, true, true])];
        assert!(matches!(
            verdict(&cands, &two),
            ProbeVerdict::Winner { index: 0, .. }
        ));
    }

    #[test]
    fn duplicate_small_url_counts_once() {
        let cands = [cand(0)];
        let mut r = result(0, Some(262_144), [true, false, false]);
        r.targets.push(target(PROBE_URL_CF_TRACE, true, 0));
        assert_eq!(verdict(&cands, &[r]), ProbeVerdict::AllFailed);
    }

    #[test]
    fn first_pass_wins_regardless_of_result_order() {
        let cands = [cand(0), cand(1), cand(2)];
        let res = [
            result(2, Some(262_144), [true; 3]),
            result(1, Some(262_144), [true; 3]),
            result(0, Some(0), [false; 3]),
        ];
        assert_eq!(
            verdict(&cands, &res),
            ProbeVerdict::Winner {
                index: 1,
                overlay: cands[1].overlay
            }
        );
    }

    #[test]
    fn session_proof_accepts_full_bulk_with_blocked_small_targets() {
        // Field log: t3 (bulk) ok:200 while the IP-literal small targets timed out.
        let partial = result(0, Some(262_144), [false, false, true]);
        assert!(session_egress_proven(&partial));
        assert!(
            !candidate_passes(&partial),
            "candidate ranking stays strict: the gate rule must not leak into it"
        );
        let none = result(0, Some(262_144), [false; 3]);
        assert!(session_egress_proven(&none));
    }

    #[test]
    fn session_proof_rejects_frozen_bulk_and_single_small() {
        assert!(!session_egress_proven(&result(
            0,
            Some(16_384),
            [true, false, false]
        )));
        assert!(!session_egress_proven(&result(
            0,
            None,
            [true, false, false]
        )));
        assert!(session_egress_proven(&result(0, None, [true, true, false])));
        let mut lying = result(0, Some(16_384), [false; 3]);
        lying.targets.last_mut().unwrap().ok = true;
        assert!(!session_egress_proven(&lying));
        assert!(!session_egress_proven(&CandidateResult {
            index: 0,
            targets: vec![]
        }));
    }

    #[test]
    fn missing_results_fail() {
        assert_eq!(verdict(&[cand(0)], &[]), ProbeVerdict::AllFailed);
        assert_eq!(verdict(&[], &[]), ProbeVerdict::AllFailed);
    }
}
