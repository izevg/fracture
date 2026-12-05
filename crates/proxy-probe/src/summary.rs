//! Redacted one-line summary of a candidate result for diagnostics logs.
//!
//! Only candidate index, target position, outcome, status, elapsed time and byte
//! count appear: no URLs, hosts, credentials or ports.

use proxy_core::xray::connect::CandidateResult;

/// `cand=<index> t0=ok:204:312ms t1=err:read_timeout:6001ms ...`.
#[must_use]
pub fn summarize(result: &CandidateResult) -> String {
    let mut line = format!("cand={}", result.index);
    for (position, target) in result.targets.iter().enumerate() {
        let outcome = match target.error_kind {
            None => "ok".to_owned(),
            Some(kind) => format!("err:{kind:?}"),
        };
        let status = target
            .status
            .map_or_else(|| "-".to_owned(), |status| status.to_string());
        line.push_str(&format!(
            " t{position}={outcome}:{status}:{}ms:{}B",
            target.elapsed_ms, target.bytes
        ));
    }
    line
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::xray::connect::{ProbeErrorKind, TargetResult};

    #[test]
    fn summary_has_no_url_and_shows_outcomes() {
        let result = CandidateResult {
            index: 2,
            targets: vec![
                TargetResult {
                    url: "https://secret.example/x".into(),
                    ok: true,
                    status: Some(204),
                    bytes: 0,
                    elapsed_ms: 310,
                    transfer_ms: None,
                    error_kind: None,
                },
                TargetResult {
                    url: "https://secret.example/y".into(),
                    ok: false,
                    status: None,
                    bytes: 1024,
                    elapsed_ms: 6001,
                    transfer_ms: None,
                    error_kind: Some(ProbeErrorKind::ReadTimeout),
                },
            ],
        };
        let line = summarize(&result);
        assert_eq!(
            line,
            "cand=2 t0=ok:204:310ms:0B t1=err:ReadTimeout:-:6001ms:1024B"
        );
        assert!(!line.contains("secret"));
    }
}
