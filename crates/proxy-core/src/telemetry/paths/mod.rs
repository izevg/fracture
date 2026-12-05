//! Per-path transport telemetry and comparison contracts.
//!
//! Pure domain types and deterministic scoring: no I/O, no runtime side effects.
//! Both desktop (`proxy-service`) and Android (`tauri/mobile`) populate these
//! DTOs from real probes of configured, permitted paths only.

use serde::{Deserialize, Serialize};

use crate::consts::net::{
    DIRECT_PATH_LABEL, ICE_SIGNALING_LABEL, PROBE_URL_BULK_4M, WEBRTC_SIGNALING_LABEL,
};
use crate::relay::RelayProvider;
use crate::telemetry::metrics::compute_bps;
use crate::xray::connect::{
    session_egress_proven, CandidateResult, ProbeErrorKind, ProbeTargetKind, PROBE_TARGETS,
};

/// Path transport kind (Direct or a configured relay provider).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum TransportPathKind {
    Direct,
    VkTurn,
    TelemostSfu,
}

impl TransportPathKind {
    /// Human-readable technical label for HUD display.
    #[must_use]
    pub const fn display_label(self) -> &'static str {
        match self {
            Self::Direct => DIRECT_PATH_LABEL,
            Self::VkTurn => ICE_SIGNALING_LABEL,
            Self::TelemostSfu => WEBRTC_SIGNALING_LABEL,
        }
    }
}

impl From<RelayProvider> for TransportPathKind {
    fn from(provider: RelayProvider) -> Self {
        match provider {
            RelayProvider::VkTurn => Self::VkTurn,
            RelayProvider::TelemostSfu => Self::TelemostSfu,
        }
    }
}

/// Whether a configured transport path is permitted and runnable right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum PathAvailability {
    /// Configured, unexpired, and permitted by user consent and platform.
    Ready,
    /// Configured in the active manifest, but user relay fallback consent is off.
    ConsentRequired,
    /// Configured, but unsupported in the current mode or platform build.
    UnsupportedOnPlatform,
    /// Not present or expired in the active subscription manifest.
    NotConfigured,
}

/// Measurement status of a configured transport path.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum PathProbeState {
    #[default]
    Untested,
    Probing,
    /// Egress proven and bulk throughput measured.
    Reachable,
    /// Egress proven on small targets, but bulk transfer failed or was skipped.
    Degraded,
    /// Path could not be prepared or failed egress verification.
    Failed,
}

/// Measured latency, download throughput, and reachability for one transport path.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TransportPathMetrics {
    /// `"direct"` for the direct path, or the publisher `binding_id` for a relay path.
    pub id: String,
    pub kind: TransportPathKind,
    pub label: String,
    pub availability: PathAvailability,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub state: PathProbeState,
    /// Relay bootstrap/prepare time in milliseconds (`None` for Direct).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prepare_ms: Option<u32>,
    /// Median latency of successful small HTTPS probe targets in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ping_ms: Option<u32>,
    /// Measured download throughput in bytes/second from the bulk probe target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub download_bps: Option<u64>,
    /// Bytes transferred during the bulk speed probe.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub bulk_bytes: Option<u64>,
    /// Elapsed time of the bulk speed probe in milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bulk_elapsed_ms: Option<u32>,
    #[serde(default)]
    pub targets_ok: u8,
    #[serde(default)]
    pub targets_total: u8,
    /// Unix epoch milliseconds when this path was last measured.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub measured_at: Option<i64>,
    /// Effective expiry (Unix seconds) for a manifest relay binding.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub expires_at: Option<i64>,
    /// Typed machine-readable error code when `state == PathProbeState::Failed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
}

/// Snapshot of configured/permitted transport paths and comparison measurements.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct TransportPathsSnapshot {
    #[serde(default)]
    pub relay_fallback_allowed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_path_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_kind: Option<TransportPathKind>,
    #[serde(default)]
    pub comparing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub last_compared_at: Option<i64>,
    /// Best reachable path id selected by [`recommend_transport_path`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_path_id: Option<String>,
    #[serde(default)]
    pub paths: Vec<TransportPathMetrics>,
}

/// Maximum age before a path comparison measurement should be treated as stale (5 min).
pub const PATH_METRICS_STALE_AFTER_MS: u64 = 300_000;

/// Derived metrics from a [`CandidateResult`] probe run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathProbeSummary {
    pub state: PathProbeState,
    pub ping_ms: Option<u32>,
    pub download_bps: Option<u64>,
    pub bulk_bytes: Option<u64>,
    pub bulk_elapsed_ms: Option<u32>,
    pub targets_ok: u8,
    pub targets_total: u8,
    pub error_code: Option<String>,
}

/// Computes latency, bulk download throughput (bytes/sec), and reachability verdict
/// from a raw `proxy-probe` [`CandidateResult`].
#[must_use]
pub fn summarize_path_probe(result: &CandidateResult) -> PathProbeSummary {
    let mut small_latencies: Vec<u32> = Vec::new();
    let mut bulk_bytes: Option<u64> = None;
    let mut bulk_elapsed_ms: Option<u32> = None;
    let mut download_bps: Option<u64> = None;
    let mut bulk_ok = false;
    let mut targets_ok: u8 = 0;
    let mut first_error: Option<ProbeErrorKind> = None;

    for target in &result.targets {
        let kind = if target.url == PROBE_URL_BULK_4M {
            ProbeTargetKind::Bulk
        } else {
            PROBE_TARGETS
                .iter()
                .find(|def| def.url == target.url)
                .map(|def| def.kind)
                .unwrap_or(ProbeTargetKind::Small)
        };

        if target.ok {
            targets_ok = targets_ok.saturating_add(1);
            match kind {
                ProbeTargetKind::Small => {
                    small_latencies.push(target.elapsed_ms.max(1));
                }
                ProbeTargetKind::Bulk => {
                    bulk_ok = true;
                    bulk_bytes = Some(target.bytes);
                    let effective_ms = effective_bulk_elapsed_ms(target);
                    bulk_elapsed_ms = Some(effective_ms);
                    download_bps = compute_bps(target.bytes, u64::from(effective_ms));
                }
            }
        } else if first_error.is_none() {
            first_error = target.error_kind;
        }
    }

    let ping_ms = median_u32(&mut small_latencies);
    let proven = session_egress_proven(result);
    let state = if proven && bulk_ok {
        PathProbeState::Reachable
    } else if proven {
        PathProbeState::Degraded
    } else {
        PathProbeState::Failed
    };

    let error_code = if state == PathProbeState::Failed {
        Some(probe_error_code(first_error).to_string())
    } else {
        None
    };

    PathProbeSummary {
        state,
        ping_ms,
        download_bps,
        bulk_bytes,
        bulk_elapsed_ms,
        targets_ok,
        targets_total: u8::try_from(result.targets.len()).unwrap_or(u8::MAX),
        error_code,
    }
}

/// Prefers pure body-transfer duration (`transfer_ms`) once enough payload or
/// transfer time elapsed that initial TCP buffer bursts cannot skew the rate.
fn effective_bulk_elapsed_ms(target: &crate::xray::connect::TargetResult) -> u32 {
    const MIN_SMALL_TRANSFER_MS: u32 = 50;
    const SUSTAINED_BYTES_FLOOR: u64 = 1_048_576;
    match target.transfer_ms {
        Some(ms)
            if ms > 0 && (ms >= MIN_SMALL_TRANSFER_MS || target.bytes >= SUSTAINED_BYTES_FLOOR) =>
        {
            ms
        }
        _ => target.elapsed_ms.max(1),
    }
}

/// Applies a [`PathProbeSummary`] onto an existing [`TransportPathMetrics`] entry.
pub fn apply_probe_summary(
    entry: &mut TransportPathMetrics,
    summary: PathProbeSummary,
    prepare_ms: Option<u32>,
    measured_at: i64,
) {
    entry.state = summary.state;
    entry.prepare_ms = prepare_ms;
    entry.ping_ms = summary.ping_ms;
    entry.download_bps = summary.download_bps;
    entry.bulk_bytes = summary.bulk_bytes;
    entry.bulk_elapsed_ms = summary.bulk_elapsed_ms;
    entry.targets_ok = summary.targets_ok;
    entry.targets_total = summary.targets_total;
    entry.measured_at = Some(measured_at);
    entry.error_code = summary.error_code;
}

/// Selects the best reachable path id among configured paths.
///
/// Ranking order:
/// 1. `Reachable` strictly beats `Degraded` (untested/probing/failed are never recommended).
/// 2. Higher measured `download_bps` when both paths have a bulk speed measurement
///    (within a 15% speed band, lower `ping_ms` wins).
/// 3. Lower `ping_ms` when speed is absent or comparable.
/// 4. Deterministic tie-breaker: `Direct` > `VkTurn` > `TelemostSfu`, then `id`.
#[must_use]
pub fn recommend_transport_path(paths: &[TransportPathMetrics]) -> Option<String> {
    let mut candidates: Vec<&TransportPathMetrics> = paths
        .iter()
        .filter(|path| {
            path.availability == PathAvailability::Ready
                && matches!(
                    path.state,
                    PathProbeState::Reachable | PathProbeState::Degraded
                )
        })
        .collect();

    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by(|a, b| compare_reachable_paths(a, b));
    candidates.first().map(|best| best.id.clone())
}

fn compare_reachable_paths(
    a: &TransportPathMetrics,
    b: &TransportPathMetrics,
) -> std::cmp::Ordering {
    use std::cmp::Ordering;

    let rank_state = |state: PathProbeState| match state {
        PathProbeState::Reachable => 0u8,
        PathProbeState::Degraded => 1u8,
        _ => 2u8,
    };
    let state_cmp = rank_state(a.state).cmp(&rank_state(b.state));
    if state_cmp != Ordering::Equal {
        return state_cmp;
    }

    if let (Some(bps_a), Some(bps_b)) = (a.download_bps, b.download_bps) {
        let hi = bps_a.max(bps_b);
        let diff = bps_a.abs_diff(bps_b);
        // Prefer the faster path when speed differs by more than 15%.
        if hi > 0 && diff.saturating_mul(100) > hi.saturating_mul(15) {
            return bps_b.cmp(&bps_a);
        }
    } else if a.download_bps.is_some() != b.download_bps.is_some() {
        return b.download_bps.is_some().cmp(&a.download_bps.is_some());
    }

    match (a.ping_ms, b.ping_ms) {
        (Some(pa), Some(pb)) if pa != pb => return pa.cmp(&pb),
        (Some(_), None) => return Ordering::Less,
        (None, Some(_)) => return Ordering::Greater,
        _ => {}
    }

    let kind_rank = |kind: TransportPathKind| match kind {
        TransportPathKind::Direct => 0u8,
        TransportPathKind::VkTurn => 1u8,
        TransportPathKind::TelemostSfu => 2u8,
    };
    kind_rank(a.kind)
        .cmp(&kind_rank(b.kind))
        .then_with(|| a.id.cmp(&b.id))
}

fn median_u32(values: &mut [u32]) -> Option<u32> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable();
    let mid = values.len() / 2;
    if values.len() % 2 == 1 {
        Some(values[mid])
    } else {
        Some(u32::midpoint(values[mid - 1], values[mid]))
    }
}

fn probe_error_code(kind: Option<ProbeErrorKind>) -> &'static str {
    match kind {
        Some(ProbeErrorKind::DialTimeout) => "probe.dial_timeout",
        Some(ProbeErrorKind::ReadTimeout) => "probe.read_timeout",
        Some(ProbeErrorKind::TlsFailed) => "probe.tls_failed",
        Some(ProbeErrorKind::ProxyRefused) => "probe.proxy_refused",
        Some(ProbeErrorKind::ShortRead) => "probe.short_read",
        Some(ProbeErrorKind::HttpStatus) => "probe.http_status",
        Some(ProbeErrorKind::Other) | None => "probe.egress_failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::net::{
        PROBE_URL_BULK_256K, PROBE_URL_CF_TRACE, PROBE_URL_GOOGLE_DNS, PROBE_URL_GSTATIC_204,
    };
    use crate::xray::connect::TargetResult;

    fn ok_target(url: &str, bytes: u64, elapsed_ms: u32) -> TargetResult {
        TargetResult {
            url: url.to_string(),
            ok: true,
            status: Some(200),
            bytes,
            elapsed_ms,
            transfer_ms: None,
            error_kind: None,
        }
    }

    fn failed_target(url: &str, kind: ProbeErrorKind) -> TargetResult {
        TargetResult {
            url: url.to_string(),
            ok: false,
            status: None,
            bytes: 0,
            elapsed_ms: 5_000,
            transfer_ms: None,
            error_kind: Some(kind),
        }
    }

    #[test]
    fn summarize_prefers_body_transfer_ms_for_sustained_4m_and_slow_relay_bulk() {
        let fast_4m = CandidateResult {
            index: 0,
            targets: vec![
                ok_target(PROBE_URL_CF_TRACE, 128, 120),
                ok_target(PROBE_URL_GSTATIC_204, 0, 100),
                TargetResult {
                    url: PROBE_URL_BULK_4M.to_string(),
                    ok: true,
                    status: Some(200),
                    bytes: 4_194_304,
                    elapsed_ms: 900,
                    transfer_ms: Some(400),
                    error_kind: None,
                },
            ],
        };
        let fast_summary = summarize_path_probe(&fast_4m);
        assert_eq!(fast_summary.state, PathProbeState::Reachable);
        assert_eq!(fast_summary.bulk_bytes, Some(4_194_304));
        assert_eq!(fast_summary.bulk_elapsed_ms, Some(400));
        assert_eq!(fast_summary.download_bps, Some(10_485_760));

        // Tiny buffered 256 KiB transfer (< 50 ms) falls back to elapsed_ms to avoid buffer spikes.
        let buffered_256k = CandidateResult {
            index: 0,
            targets: vec![
                ok_target(PROBE_URL_CF_TRACE, 128, 100),
                ok_target(PROBE_URL_GSTATIC_204, 0, 100),
                TargetResult {
                    url: PROBE_URL_BULK_256K.to_string(),
                    ok: true,
                    status: Some(200),
                    bytes: 262_144,
                    elapsed_ms: 500,
                    transfer_ms: Some(2),
                    error_kind: None,
                },
            ],
        };
        let buf_summary = summarize_path_probe(&buffered_256k);
        assert_eq!(buf_summary.bulk_elapsed_ms, Some(500));
        assert_eq!(buf_summary.download_bps, Some(524_288));
    }

    #[test]
    fn summarize_path_probe_computes_median_ping_and_bulk_speed() {
        let result = CandidateResult {
            index: 0,
            targets: vec![
                ok_target(PROBE_URL_CF_TRACE, 128, 110),
                ok_target(PROBE_URL_GOOGLE_DNS, 64, 70),
                ok_target(PROBE_URL_GSTATIC_204, 0, 90),
                ok_target(PROBE_URL_BULK_256K, 262_144, 500),
            ],
        };

        let summary = summarize_path_probe(&result);
        assert_eq!(summary.state, PathProbeState::Reachable);
        assert_eq!(summary.ping_ms, Some(90));
        assert_eq!(summary.bulk_bytes, Some(262_144));
        assert_eq!(summary.bulk_elapsed_ms, Some(500));
        assert_eq!(summary.download_bps, Some(524_288));
        assert_eq!(summary.targets_ok, 4);
        assert_eq!(summary.targets_total, 4);
        assert_eq!(summary.error_code, None);
    }

    #[test]
    fn summarize_marks_degraded_when_small_targets_pass_without_bulk() {
        let result = CandidateResult {
            index: 0,
            targets: vec![
                ok_target(PROBE_URL_GSTATIC_204, 0, 120),
                ok_target(PROBE_URL_CF_TRACE, 64, 140),
                failed_target(PROBE_URL_BULK_256K, ProbeErrorKind::ReadTimeout),
            ],
        };

        let summary = summarize_path_probe(&result);
        assert_eq!(summary.state, PathProbeState::Degraded);
        assert_eq!(summary.ping_ms, Some(130));
        assert_eq!(summary.download_bps, None);
        assert_eq!(summary.error_code, None);
    }

    #[test]
    fn summarize_marks_failed_with_typed_error_code() {
        let result = CandidateResult {
            index: 0,
            targets: vec![failed_target(
                PROBE_URL_GSTATIC_204,
                ProbeErrorKind::TlsFailed,
            )],
        };

        let summary = summarize_path_probe(&result);
        assert_eq!(summary.state, PathProbeState::Failed);
        assert_eq!(summary.ping_ms, None);
        assert_eq!(summary.download_bps, None);
        assert_eq!(summary.error_code.as_deref(), Some("probe.tls_failed"));
    }

    #[test]
    fn recommend_picks_faster_reachable_between_vk_and_telemost() {
        let mk = |id: &str,
                  kind: TransportPathKind,
                  state: PathProbeState,
                  ping: Option<u32>,
                  bps: Option<u64>| TransportPathMetrics {
            id: id.to_string(),
            kind,
            label: kind.display_label().to_string(),
            availability: PathAvailability::Ready,
            active: false,
            state,
            prepare_ms: None,
            ping_ms: ping,
            download_bps: bps,
            bulk_bytes: None,
            bulk_elapsed_ms: None,
            targets_ok: 4,
            targets_total: 4,
            measured_at: Some(1_000),
            expires_at: None,
            error_code: None,
        };

        let paths = vec![
            mk(
                "direct",
                TransportPathKind::Direct,
                PathProbeState::Failed,
                None,
                None,
            ),
            mk(
                "telemost-1",
                TransportPathKind::TelemostSfu,
                PathProbeState::Reachable,
                Some(180),
                Some(450_000),
            ),
            mk(
                "vk-1",
                TransportPathKind::VkTurn,
                PathProbeState::Reachable,
                Some(95),
                Some(1_200_000),
            ),
        ];

        assert_eq!(recommend_transport_path(&paths).as_deref(), Some("vk-1"));
    }

    #[test]
    fn recommend_prefers_lower_ping_when_speeds_are_within_15_percent() {
        let mk = |id: &str, kind: TransportPathKind, ping: u32, bps: u64| TransportPathMetrics {
            id: id.to_string(),
            kind,
            label: kind.display_label().to_string(),
            availability: PathAvailability::Ready,
            active: false,
            state: PathProbeState::Reachable,
            prepare_ms: None,
            ping_ms: Some(ping),
            download_bps: Some(bps),
            bulk_bytes: None,
            bulk_elapsed_ms: None,
            targets_ok: 4,
            targets_total: 4,
            measured_at: Some(1_000),
            expires_at: None,
            error_code: None,
        };

        let paths = vec![
            mk("telemost-1", TransportPathKind::TelemostSfu, 210, 1_050_000),
            mk("vk-1", TransportPathKind::VkTurn, 85, 1_000_000),
        ];

        assert_eq!(recommend_transport_path(&paths).as_deref(), Some("vk-1"));
    }

    #[test]
    fn recommend_ignores_unpermitted_or_untested_paths() {
        let mut path = TransportPathMetrics {
            id: "vk-1".to_string(),
            kind: TransportPathKind::VkTurn,
            label: ICE_SIGNALING_LABEL.to_string(),
            availability: PathAvailability::ConsentRequired,
            active: false,
            state: PathProbeState::Reachable,
            prepare_ms: None,
            ping_ms: Some(40),
            download_bps: Some(2_000_000),
            bulk_bytes: None,
            bulk_elapsed_ms: None,
            targets_ok: 4,
            targets_total: 4,
            measured_at: Some(1_000),
            expires_at: None,
            error_code: None,
        };
        assert_eq!(recommend_transport_path(&[path.clone()]), None);
        path.availability = PathAvailability::Ready;
        path.state = PathProbeState::Untested;
        assert_eq!(recommend_transport_path(&[path]), None);
    }
}
