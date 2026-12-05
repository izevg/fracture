//! Probe contract types and constants. canon.connect-carousel C4, C5, C7.

use serde::{Deserialize, Serialize};

use super::overlay::ConnectOverlay;
use crate::consts::net::{
    PROBE_BULK_MIN_BYTES, PROBE_URL_BULK_256K, PROBE_URL_CF_TRACE, PROBE_URL_GOOGLE_DNS,
    PROBE_URL_GSTATIC_204,
};
use crate::error::IpcErrorKind;

/// Per-candidate probe timeout. canon.connect-carousel C5.
pub const PROBE_CANDIDATE_TIMEOUT_MS: u32 = 6_000;
/// Whole probe-run budget. canon.connect-carousel C5.
pub const PROBE_RUN_BUDGET_MS: u32 = 20_000;
/// Budget when only the last-good candidate is probed. canon.connect-carousel C7.
pub const PROBE_FAST_PATH_BUDGET_MS: u32 = 8_000;
/// Candidates probed concurrently. canon.connect-carousel C5.
pub const PROBE_CONCURRENCY: usize = 3;
/// Maximum candidates per run. canon.connect-carousel C4.
pub const PROBE_MAX_CANDIDATES: usize = 6;
/// Minimum seconds between automatic re-probes. canon.connect-carousel C7.
pub const REPROBE_COOLDOWN_SECS: u64 = 300;
/// Maximum automatic re-probes per session. canon.connect-carousel C7.
pub const REPROBE_MAX_PER_SESSION: u32 = 3;

/// Probe target class. canon.connect-carousel C5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeTargetKind {
    Small,
    Bulk,
}

/// One probe target. canon.connect-carousel C5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ProbeTarget {
    pub url: &'static str,
    pub kind: ProbeTargetKind,
    /// Exact status required; `None` = any HTTP status counts as reachable.
    pub expect_status: Option<u16>,
    /// Body bytes that must be read in full (bulk only).
    pub min_bytes: Option<u64>,
}

/// PASS = bulk completes AND at least 2 small targets succeed. canon.connect-carousel C5.
pub const PROBE_TARGETS: &[ProbeTarget] = &[
    ProbeTarget {
        url: PROBE_URL_CF_TRACE,
        kind: ProbeTargetKind::Small,
        expect_status: Some(200),
        min_bytes: None,
    },
    ProbeTarget {
        url: PROBE_URL_GOOGLE_DNS,
        kind: ProbeTargetKind::Small,
        expect_status: None,
        min_bytes: None,
    },
    ProbeTarget {
        url: PROBE_URL_GSTATIC_204,
        kind: ProbeTargetKind::Small,
        expect_status: Some(204),
        min_bytes: None,
    },
    ProbeTarget {
        url: PROBE_URL_BULK_256K,
        kind: ProbeTargetKind::Bulk,
        expect_status: Some(200),
        min_bytes: Some(PROBE_BULK_MIN_BYTES),
    },
];

/// Where a candidate came from. canon.connect-carousel C4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CandidateOrigin {
    LastGood,
    Profile,
    Supplement,
}

/// One planned candidate; `index` is the planner order. canon.connect-carousel C4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct Candidate {
    pub index: u8,
    pub overlay: ConnectOverlay,
    pub origin: CandidateOrigin,
}

/// Why a probe target failed (typed; never matched on text). canon.connect-carousel C5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeErrorKind {
    DialTimeout,
    ReadTimeout,
    TlsFailed,
    ProxyRefused,
    ShortRead,
    HttpStatus,
    Other,
}

/// Outcome of one target for one candidate. canon.connect-carousel C5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct TargetResult {
    pub url: String,
    pub ok: bool,
    #[serde(default)]
    pub status: Option<u16>,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub elapsed_ms: u32,
    /// Pure body download duration after HTTP response headers arrived (Bulk only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub transfer_ms: Option<u32>,
    #[serde(default)]
    pub error_kind: Option<ProbeErrorKind>,
}

/// All target outcomes for one candidate. canon.connect-carousel C5.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct CandidateResult {
    pub index: u8,
    #[serde(default)]
    pub targets: Vec<TargetResult>,
}

/// Run verdict: first PASS in planner order wins. canon.connect-carousel C5/C7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProbeVerdict {
    Winner { index: u8, overlay: ConnectOverlay },
    AllFailed,
}

/// Which method the active session uses. canon.connect-carousel C8.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub enum ConnectMethodSource {
    #[default]
    Profile,
    Overlay,
}

/// Read-only status exposed to the UI (no knob details). canon.connect-carousel C8.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[serde(rename_all = "snake_case")]
pub struct ConnectMethodStatus {
    #[serde(default)]
    pub source: ConnectMethodSource,
    #[serde(default)]
    pub probing: bool,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_probe_unix: Option<u64>,
    /// Typed probe outcome; UI must match this, never message text (C7).
    /// - `Some(ConnectProbeExhausted)`: carousel all-fail, session runs verbatim.
    /// - `Some(ConnectProbeUnavailable)`: the probe could not run.
    /// - `None`: proof obtained, or carousel disabled.
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(optional = nullable))]
    pub error_kind: Option<IpcErrorKind>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xray::connect::overlay::UtlsFingerprint;

    #[test]
    fn status_without_error_kind_deserializes_as_none() {
        let s: ConnectMethodStatus =
            serde_json::from_str(r#"{"source":"profile","probing":false}"#).unwrap();
        assert_eq!(s.error_kind, None);
    }

    #[test]
    fn status_error_kind_roundtrip() {
        for kind in [
            IpcErrorKind::ConnectProbeExhausted,
            IpcErrorKind::ConnectProbeUnavailable,
        ] {
            let s = ConnectMethodStatus {
                error_kind: Some(kind),
                ..Default::default()
            };
            let back: ConnectMethodStatus =
                serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
            assert_eq!(back, s);
        }
    }

    #[test]
    fn targets_have_exactly_one_bulk_with_256k() {
        let bulk: Vec<_> = PROBE_TARGETS
            .iter()
            .filter(|t| t.kind == ProbeTargetKind::Bulk)
            .collect();
        assert_eq!(bulk.len(), 1);
        assert_eq!(bulk[0].min_bytes, Some(262_144));
        assert_eq!(
            PROBE_TARGETS
                .iter()
                .filter(|t| t.kind == ProbeTargetKind::Small)
                .count(),
            3
        );
    }

    #[test]
    fn verdict_and_candidate_roundtrip() {
        let overlay = ConnectOverlay {
            fingerprint: Some(UtlsFingerprint::Firefox),
            hello_fragment: true,
            ..Default::default()
        };
        let v = ProbeVerdict::Winner { index: 5, overlay };
        let json = serde_json::to_string(&v).unwrap();
        assert_eq!(serde_json::from_str::<ProbeVerdict>(&json).unwrap(), v);
        let json = serde_json::to_string(&ProbeVerdict::AllFailed).unwrap();
        assert_eq!(json, r#""all_failed""#);

        let c = Candidate {
            index: 0,
            overlay,
            origin: CandidateOrigin::LastGood,
        };
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""origin":"last_good""#));
        assert_eq!(serde_json::from_str::<Candidate>(&json).unwrap(), c);
    }

    #[test]
    fn candidate_result_roundtrip_all_error_kinds() {
        use ProbeErrorKind::*;
        let targets: Vec<_> = [
            DialTimeout,
            ReadTimeout,
            TlsFailed,
            ProxyRefused,
            ShortRead,
            HttpStatus,
            Other,
        ]
        .into_iter()
        .map(|k| TargetResult {
            url: "u".into(),
            ok: false,
            status: Some(503),
            bytes: 10,
            elapsed_ms: 20,
            transfer_ms: None,
            error_kind: Some(k),
        })
        .collect();
        let r = CandidateResult { index: 2, targets };
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<CandidateResult>(&json).unwrap(), r);
        let sparse: TargetResult = serde_json::from_str(r#"{"url":"u","ok":true}"#).unwrap();
        assert_eq!(sparse.error_kind, None);
    }

    #[test]
    fn method_status_defaults_and_roundtrip() {
        let s: ConnectMethodStatus = serde_json::from_str("{}").unwrap();
        assert_eq!(s, ConnectMethodStatus::default());
        let s = ConnectMethodStatus {
            source: ConnectMethodSource::Overlay,
            probing: true,
            last_probe_unix: Some(1),
            error_kind: None,
        };
        let json = serde_json::to_string(&s).unwrap();
        assert!(json.contains(r#""source":"overlay""#));
        assert_eq!(
            serde_json::from_str::<ConnectMethodStatus>(&json).unwrap(),
            s
        );
    }
}
