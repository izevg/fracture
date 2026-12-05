//! Runtime telemetry DTOs and sampling policy for proxy throughput and latency.

use serde::{Deserialize, Serialize};

/// Where the latest metrics sample was obtained.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum MetricsSource {
    /// Xray `/debug/vars` stats counters.
    XrayStats,
    /// Xray burst observatory ping/latency.
    XrayObservatory,
    /// OS-level network counters when Xray stats are unavailable.
    OsFallback,
    /// Byte counters of the process that owns the tunnel (Android VpnService uid,
    /// excluded from its own TUN): wire traffic incl. transport overhead; no latency.
    ProcessCounters,
    /// No sample source is currently reachable.
    #[default]
    Unavailable,
}

/// Point-in-time runtime metrics exposed to the UI via IPC.
///
/// Throughput rates `rx_bps` and `tx_bps` are in **bytes/second** (kept under their
/// original wire field names for backward compatibility; UI converts `bytes/s * 8` for
/// bitrates).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct RuntimeMetricsSnapshot {
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ping_ms: Option<u32>,
    /// Unix epoch milliseconds when `ping_ms` was last freshly measured.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub ping_sampled_at: Option<i64>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub rx_bytes_total: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tx_bytes_total: u64,
    /// Download rate in bytes/second.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub rx_bps: Option<u64>,
    /// Upload rate in bytes/second.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub tx_bps: Option<u64>,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub sampled_at: i64,
    pub source: MetricsSource,
    pub stale: bool,
    /// Unix epoch milliseconds when the current active session connected.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub connected_since: Option<i64>,
    /// Unique identifier for the current connection/telemetry session.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// Monotonic sample counter within `session_id`.
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub seq: Option<u64>,
}

/// Android `vpnMetricsSample` plugin payload (RuntimeMetricsSnapshot + session tags).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct AndroidVpnMetricsSample {
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ping_ms: Option<u32>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub ping_sampled_at: Option<i64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub rx_bytes_total: u64,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub tx_bytes_total: u64,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub rx_bps: Option<u64>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub tx_bps: Option<u64>,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub sampled_at: i64,
    #[serde(default)]
    pub source: MetricsSource,
    #[serde(default)]
    pub stale: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub connected_since: Option<i64>,
    #[serde(default)]
    pub session_id: String,
    #[serde(default)]
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub seq: u64,
}

/// Foreground polling interval (2–5 s target range).
pub const FOREGROUND_SAMPLE_INTERVAL_MS: u64 = 3_000;

/// Background polling interval (15–30 s target range).
pub const BACKGROUND_SAMPLE_INTERVAL_MS: u64 = 20_000;

/// Samples older than this threshold are considered stale for display.
pub const STALE_AFTER_MS: u64 = 15_000;

/// Ping measurements older than this threshold are expired instead of shown as live.
pub const PING_STALE_AFTER_MS: u64 = 35_000;

/// Bounded ring capacity for downsampling history.
pub const METRICS_RING_CAPACITY: usize = 60;

/// Returns whether a sample timestamp is older than [`STALE_AFTER_MS`].
pub fn is_stale(sampled_at_ms: i64, now_ms: i64) -> bool {
    let age_ms = now_ms.saturating_sub(sampled_at_ms);
    u64::try_from(age_ms).is_ok_and(|age| age > STALE_AFTER_MS)
}

/// Returns whether a ping measurement timestamp is older than [`PING_STALE_AFTER_MS`].
pub fn is_ping_stale(ping_sampled_at_ms: i64, now_ms: i64) -> bool {
    let age_ms = now_ms.saturating_sub(ping_sampled_at_ms);
    u64::try_from(age_ms).is_ok_and(|age| age > PING_STALE_AFTER_MS)
}

/// Computes bytes-per-second from a byte delta over a time window.
pub fn compute_bps(delta_bytes: u64, delta_ms: u64) -> Option<u64> {
    if delta_ms == 0 {
        return None;
    }
    Some(delta_bytes.saturating_mul(1000) / delta_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn foreground_sample_interval_in_target_range() {
        assert!((2_000..=5_000).contains(&FOREGROUND_SAMPLE_INTERVAL_MS));
    }

    #[test]
    fn background_sample_interval_in_target_range() {
        assert!((15_000..=30_000).contains(&BACKGROUND_SAMPLE_INTERVAL_MS));
    }

    #[test]
    fn metrics_ring_capacity_is_expected() {
        assert_eq!(METRICS_RING_CAPACITY, 60);
    }

    #[test]
    fn is_stale_detects_old_samples() {
        let now = 1_700_000_000_000_i64;
        assert!(!is_stale(now - 10_000, now));
        assert!(!is_stale(now - 15_000, now));
        assert!(is_stale(now - 15_001, now));
        assert!(is_stale(now - 60_000, now));
    }

    #[test]
    fn is_stale_handles_future_timestamps() {
        let now = 1_700_000_000_000_i64;
        assert!(!is_stale(now + 5_000, now));
    }

    #[test]
    fn compute_bps_returns_none_for_zero_delta() {
        assert_eq!(compute_bps(1_024, 0), None);
    }

    #[test]
    fn compute_bps_scales_bytes_over_time() {
        assert_eq!(compute_bps(3_000, 3_000), Some(1_000));
        assert_eq!(compute_bps(10_000, 2_000), Some(5_000));
    }

    #[test]
    fn runtime_metrics_snapshot_serde_roundtrip() {
        let snapshot = RuntimeMetricsSnapshot {
            ping_ms: Some(42),
            ping_sampled_at: Some(1_700_000_000_000),
            rx_bytes_total: 1_024,
            tx_bytes_total: 512,
            rx_bps: Some(1_000),
            tx_bps: Some(500),
            sampled_at: 1_700_000_000_000,
            source: MetricsSource::XrayStats,
            stale: false,
            connected_since: Some(1_699_999_900_000),
            session_id: Some("sess-1".to_string()),
            seq: Some(3),
        };
        let json = serde_json::to_string(&snapshot).unwrap();
        let decoded: RuntimeMetricsSnapshot = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded, snapshot);
    }

    #[test]
    fn runtime_metrics_snapshot_legacy_json_loads_with_none_extensions() {
        let decoded: RuntimeMetricsSnapshot = serde_json::from_str(
            r#"{"ping_ms":25,"rx_bytes_total":10,"tx_bytes_total":4,"sampled_at":1,"source":"xray_stats","stale":false}"#,
        )
        .unwrap();
        assert_eq!(decoded.ping_ms, Some(25));
        assert_eq!(decoded.ping_sampled_at, None);
        assert_eq!(decoded.connected_since, None);
        assert_eq!(decoded.session_id, None);
        assert_eq!(decoded.seq, None);
    }

    #[test]
    fn metrics_source_serde_roundtrip() {
        for source in [
            MetricsSource::XrayStats,
            MetricsSource::XrayObservatory,
            MetricsSource::OsFallback,
            MetricsSource::ProcessCounters,
            MetricsSource::Unavailable,
        ] {
            let json = serde_json::to_string(&source).unwrap();
            let decoded: MetricsSource = serde_json::from_str(&json).unwrap();
            assert_eq!(decoded, source);
        }
    }

    #[test]
    fn android_vpn_metrics_sample_defaults_session_and_seq() {
        let decoded: AndroidVpnMetricsSample = serde_json::from_str(
            r#"{"rx_bytes_total":10,"tx_bytes_total":4,"sampled_at":1,"source":"xray_stats","stale":false}"#,
        )
        .unwrap();
        assert_eq!(decoded.session_id, "");
        assert_eq!(decoded.seq, 0);
        assert_eq!(decoded.rx_bps, None);
        assert_eq!(decoded.tx_bps, None);
        assert_eq!(decoded.source, MetricsSource::XrayStats);
    }

    #[test]
    fn metrics_source_process_counters_wire_name_and_legacy_values() {
        assert_eq!(
            serde_json::to_string(&MetricsSource::ProcessCounters).unwrap(),
            r#""process_counters""#
        );
        for (raw, want) in [
            (r#""os_fallback""#, MetricsSource::OsFallback),
            (r#""xray_stats""#, MetricsSource::XrayStats),
        ] {
            assert_eq!(serde_json::from_str::<MetricsSource>(raw).unwrap(), want);
        }
    }
}
