//! Xray `/debug/vars` metrics sampling with per-session bounded ring history.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use chrono::Utc;
use proxy_core::telemetry::metrics::{
    is_ping_stale, BACKGROUND_SAMPLE_INTERVAL_MS, FOREGROUND_SAMPLE_INTERVAL_MS,
    METRICS_RING_CAPACITY, PING_STALE_AFTER_MS,
};
use proxy_core::{
    compute_bps, is_stale, metrics_listen_port, parse_xray_debug_vars, MetricsSource,
    RuntimeMetricsSnapshot,
};
use serde_json::Value;

use crate::connect::QualitySample;

const HTTP_TIMEOUT: Duration = Duration::from_secs(2);
const ACTIVE_PING_INTERVAL: Duration = Duration::from_secs(15);

static GLOBAL_STORE: OnceLock<MetricsStore> = OnceLock::new();
static DEBUG_VARS_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// Thread-safe store for the active session's metrics snapshot and ring history.
pub struct MetricsStore {
    inner: Mutex<MetricsStoreInner>,
}

struct CachedPing {
    ping_ms: u32,
    measured_at_monotonic: Instant,
    measured_at_epoch_ms: i64,
}

struct MetricsStoreInner {
    session_id: Option<String>,
    connected_since: Option<i64>,
    seq: u64,
    ring: VecDeque<RuntimeMetricsSnapshot>,
    latest: RuntimeMetricsSnapshot,
    last_sample_ms: Option<i64>,
    last_sample_monotonic: Option<Instant>,
    cached_ping: Option<CachedPing>,
    last_active_ping_attempt: Option<Instant>,
}

impl MetricsStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MetricsStoreInner {
                session_id: None,
                connected_since: None,
                seq: 0,
                ring: VecDeque::with_capacity(METRICS_RING_CAPACITY),
                latest: empty_snapshot(),
                last_sample_ms: None,
                last_sample_monotonic: None,
                cached_ping: None,
                last_active_ping_attempt: None,
            }),
        }
    }

    fn with_inner<R>(&self, f: impl FnOnce(&mut MetricsStoreInner) -> R) -> R {
        let mut guard = self.inner.lock().unwrap_or_else(|err| err.into_inner());
        f(&mut guard)
    }
}

impl Default for MetricsStore {
    fn default() -> Self {
        Self::new()
    }
}

pub(crate) fn empty_snapshot() -> RuntimeMetricsSnapshot {
    RuntimeMetricsSnapshot {
        ping_ms: None,
        ping_sampled_at: None,
        rx_bytes_total: 0,
        tx_bytes_total: 0,
        rx_bps: None,
        tx_bps: None,
        sampled_at: 0,
        source: MetricsSource::Unavailable,
        stale: true,
        connected_since: None,
        session_id: None,
        seq: None,
    }
}

/// Returns the process-global metrics store.
pub fn global() -> &'static MetricsStore {
    GLOBAL_STORE.get_or_init(MetricsStore::new)
}

/// Cleans up legacy persisted metrics aggregates so old sessions never leak across restarts.
pub fn configure_persistence(state_dir: &Path) {
    let legacy = state_dir.join("metrics_aggregates.json");
    if legacy.exists() {
        let _ = std::fs::remove_file(legacy);
    }
}

/// Starts a fresh telemetry session (called on connect, mode/profile switch, or relay switch).
pub fn begin_session(session_id: String, connected_since: i64) {
    global().with_inner(|inner| {
        inner.session_id = Some(session_id);
        inner.connected_since = Some(connected_since);
        inner.seq = 0;
        inner.ring.clear();
        inner.latest = empty_snapshot();
        inner.last_sample_ms = None;
        inner.last_sample_monotonic = None;
        inner.cached_ping = None;
        inner.last_active_ping_attempt = None;
    });
}

/// Clears all session telemetry on disconnect, abort, or engine stop so stale numbers never stick.
pub fn reset_session() {
    global().with_inner(|inner| {
        inner.session_id = None;
        inner.connected_since = None;
        inner.seq = 0;
        inner.ring.clear();
        inner.latest = empty_snapshot();
        inner.last_sample_ms = None;
        inner.last_sample_monotonic = None;
        inner.cached_ping = None;
        inner.last_active_ping_attempt = None;
    });
}

/// Ensures an active session exists when the engine is listening.
pub fn ensure_session(now_ms: i64) {
    global().with_inner(|inner| {
        if inner.session_id.is_none() {
            inner.session_id = Some(uuid::Uuid::new_v4().to_string());
            inner.connected_since = Some(now_ms);
            inner.seq = 0;
            inner.ring.clear();
            inner.latest = empty_snapshot();
            inner.last_sample_ms = None;
            inner.last_sample_monotonic = None;
            inner.cached_ping = None;
            inner.last_active_ping_attempt = None;
        }
    });
}

/// Milliseconds of the most recently recorded sample, if any.
pub fn last_sample_ms() -> Option<i64> {
    global().with_inner(|inner| inner.last_sample_ms)
}

/// Returns whether enough monotonic time has elapsed since the last sample.
pub fn should_sample_now(foreground: bool) -> bool {
    let interval = Duration::from_millis(if foreground {
        FOREGROUND_SAMPLE_INTERVAL_MS
    } else {
        BACKGROUND_SAMPLE_INTERVAL_MS
    });
    global().with_inner(|inner| match inner.last_sample_monotonic {
        None => true,
        Some(prev) => prev.elapsed() >= interval,
    })
}

/// Pure interval check retained for contract tests.
pub fn should_sample(last_ms: Option<i64>, now_ms: i64, foreground: bool) -> bool {
    let interval = if foreground {
        FOREGROUND_SAMPLE_INTERVAL_MS
    } else {
        BACKGROUND_SAMPLE_INTERVAL_MS
    };
    let last = last_ms.unwrap_or(0);
    now_ms.saturating_sub(last) >= i64::try_from(interval).unwrap_or(i64::MAX)
}

/// Returns whether the desktop active-ping fallback should run now (paced to avoid link contention).
pub fn should_attempt_active_ping() -> bool {
    global().with_inner(|inner| match inner.last_active_ping_attempt {
        None => true,
        Some(last) => last.elapsed() >= ACTIVE_PING_INTERVAL,
    })
}

/// Records the outcome of an active SOCKS5 latency probe (clearing stale ping on failure).
pub fn record_active_ping(ping_ms: Option<u32>, now_ms: i64) {
    let now_mono = Instant::now();
    global().with_inner(|inner| {
        inner.last_active_ping_attempt = Some(now_mono);
        inner.cached_ping = ping_ms.map(|ms| CachedPing {
            ping_ms: ms,
            measured_at_monotonic: now_mono,
            measured_at_epoch_ms: now_ms,
        });
    });
}

fn fresh_cached_ping(inner: &MetricsStoreInner) -> Option<(u32, i64)> {
    let cached = inner.cached_ping.as_ref()?;
    if cached.measured_at_monotonic.elapsed() <= Duration::from_millis(PING_STALE_AFTER_MS) {
        Some((cached.ping_ms, cached.measured_at_epoch_ms))
    } else {
        None
    }
}

fn apply_freshness(snapshot: &mut RuntimeMetricsSnapshot, now_ms: i64) {
    snapshot.stale = snapshot.sampled_at <= 0 || is_stale(snapshot.sampled_at, now_ms);
    if let Some(ping_at) = snapshot.ping_sampled_at {
        if is_ping_stale(ping_at, now_ms) {
            snapshot.ping_ms = None;
            snapshot.ping_sampled_at = None;
        }
    }
}

/// Latest snapshot with [`is_stale`] applied for display.
pub fn current_snapshot(now_ms: i64) -> RuntimeMetricsSnapshot {
    global().with_inner(|inner| {
        if inner.latest.source == MetricsSource::Unavailable && inner.latest.sampled_at <= 0 {
            return empty_snapshot();
        }
        let mut snapshot = inner.latest.clone();
        apply_freshness(&mut snapshot, now_ms);
        snapshot
    })
}

/// Latest snapshot plus bounded ring history (oldest first) for Desktop chart seeding.
pub fn history_snapshot(now_ms: i64) -> (RuntimeMetricsSnapshot, Vec<RuntimeMetricsSnapshot>) {
    global().with_inner(|inner| {
        let mut latest = inner.latest.clone();
        apply_freshness(&mut latest, now_ms);
        let samples = inner
            .ring
            .iter()
            .cloned()
            .map(|mut item| {
                apply_freshness(&mut item, now_ms);
                item
            })
            .collect();
        (latest, samples)
    })
}

/// Records a sample, computing monotonic bytes/sec from the previous entry and maintaining the ring.
pub fn record_sample(snapshot: RuntimeMetricsSnapshot) {
    record_sample_at(snapshot, Instant::now());
}

fn record_sample_at(snapshot: RuntimeMetricsSnapshot, now_mono: Instant) {
    global().with_inner(|inner| {
        let mut enriched = enrich_against_previous(snapshot, &inner.latest);
        if enriched.ping_ms.is_none() {
            if let Some((ping_ms, ping_at)) = fresh_cached_ping(inner) {
                enriched.ping_ms = Some(ping_ms);
                enriched.ping_sampled_at = Some(ping_at);
                if enriched.source == MetricsSource::Unavailable {
                    enriched.source = MetricsSource::XrayObservatory;
                }
            }
        } else if enriched.ping_sampled_at.is_none() {
            enriched.ping_sampled_at = Some(enriched.sampled_at);
        }

        if !should_record_sample(&enriched) {
            return;
        }

        let mut with_rates = enriched.clone();

        let prev_valid =
            inner.latest.source != MetricsSource::Unavailable && inner.latest.sampled_at > 0;
        let same_counter_epoch = enriched.rx_bytes_total >= inner.latest.rx_bytes_total
            && enriched.tx_bytes_total >= inner.latest.tx_bytes_total;

        if prev_valid && same_counter_epoch {
            // Prefer monotonic elapsed time to resist NTP/wall-clock jumps; fall back to
            // timestamp difference for synthetic unit-test samples recorded back-to-back.
            let wall_dt = (enriched.sampled_at > inner.latest.sampled_at)
                .then(|| u64::try_from(enriched.sampled_at - inner.latest.sampled_at).ok())
                .flatten();
            let mono_dt = inner
                .last_sample_monotonic
                .map(|prev| {
                    u64::try_from(now_mono.saturating_duration_since(prev).as_millis())
                        .unwrap_or(u64::MAX)
                })
                .filter(|&ms| ms >= 50);

            if let Some(delta_ms) = mono_dt.or(wall_dt) {
                with_rates.rx_bps = compute_bps(
                    enriched
                        .rx_bytes_total
                        .saturating_sub(inner.latest.rx_bytes_total),
                    delta_ms,
                );
                with_rates.tx_bps = compute_bps(
                    enriched
                        .tx_bytes_total
                        .saturating_sub(inner.latest.tx_bytes_total),
                    delta_ms,
                );
            }
        }

        inner.seq = inner.seq.saturating_add(1);
        with_rates.connected_since = inner.connected_since;
        with_rates.session_id = inner.session_id.clone();
        with_rates.seq = Some(inner.seq);
        with_rates.stale = false;

        if inner.ring.len() >= METRICS_RING_CAPACITY {
            inner.ring.pop_front();
        }
        inner.ring.push_back(with_rates.clone());
        inner.latest = with_rates;
        inner.last_sample_ms = Some(enriched.sampled_at);
        inner.last_sample_monotonic = Some(now_mono);
    });
}

fn should_record_sample(snapshot: &RuntimeMetricsSnapshot) -> bool {
    snapshot.source != MetricsSource::Unavailable || snapshot.ping_ms.is_some()
}

fn enrich_against_previous(
    snapshot: RuntimeMetricsSnapshot,
    latest: &RuntimeMetricsSnapshot,
) -> RuntimeMetricsSnapshot {
    if snapshot.source == MetricsSource::XrayStats {
        return snapshot;
    }

    if latest.source == MetricsSource::Unavailable || latest.sampled_at <= 0 {
        return snapshot;
    }

    let mut enriched = snapshot;
    if enriched.rx_bytes_total == 0 && enriched.tx_bytes_total == 0 {
        enriched.rx_bytes_total = latest.rx_bytes_total;
        enriched.tx_bytes_total = latest.tx_bytes_total;
    }

    if enriched.source == MetricsSource::Unavailable && enriched.ping_ms.is_some() {
        enriched.source = MetricsSource::XrayObservatory;
    }

    enriched
}

fn debug_vars_client() -> Result<&'static reqwest::Client, SampleError> {
    if let Some(client) = DEBUG_VARS_CLIENT.get() {
        return Ok(client);
    }
    let client = reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .no_proxy()
        .build()
        .map_err(SampleError::Http)?;
    Ok(DEBUG_VARS_CLIENT.get_or_init(|| client))
}

async fn fetch_debug_vars(metrics_port: u16) -> Result<Value, SampleError> {
    let url = format!(
        "http://{}:{metrics_port}/debug/vars",
        proxy_core::consts::net::LOOPBACK_HOST
    );
    debug_vars_client()?
        .get(&url)
        .send()
        .await
        .map_err(SampleError::Http)?
        .json()
        .await
        .map_err(SampleError::Http)
}

/// Fetches and parses Xray metrics from the local HTTP endpoint.
pub async fn sample_from_xray(
    metrics_port: u16,
    inbound_tag: &str,
    active_outbound_tag: Option<&str>,
) -> Result<RuntimeMetricsSnapshot, SampleError> {
    let body = fetch_debug_vars(metrics_port).await?;
    Ok(parse_xray_debug_vars(
        &body,
        inbound_tag,
        active_outbound_tag,
        Utc::now().timestamp_millis(),
    ))
}

/// Observatory verdict for the active outbound. `None` while the observatory has
/// reported nothing (a fresh session must not read as dead).
fn observatory_alive(body: &Value, active_outbound_tag: Option<&str>) -> Option<bool> {
    let section = body
        .get("observatory")
        .or_else(|| body.get("burstObservatory"))?
        .as_object()?;
    let alive_of = |entry: &Value| entry.get("alive").and_then(Value::as_bool);
    if let Some(entry) = active_outbound_tag.and_then(|tag| section.get(tag)) {
        return alive_of(entry);
    }
    let verdicts: Vec<bool> = section.values().filter_map(alive_of).collect();
    if verdicts.is_empty() {
        None
    } else {
        Some(verdicts.contains(&true))
    }
}

/// Pure half of [`sample_quality`].
pub fn quality_from_vars(
    body: &Value,
    inbound_tag: &str,
    active_outbound_tag: Option<&str>,
    at_ms: i64,
) -> QualitySample {
    let traffic = parse_xray_debug_vars(body, inbound_tag, active_outbound_tag, at_ms);
    QualitySample {
        alive: observatory_alive(body, active_outbound_tag),
        rx_bytes: traffic.rx_bytes_total,
        tx_bytes: traffic.tx_bytes_total,
        at_ms,
    }
}

/// One observation for the carousel's collapse detector (canon C7). Read-only:
/// it never writes the UI metrics ring.
pub async fn sample_quality(
    inbound_port: u16,
    inbound_tag: &str,
    active_outbound_tag: Option<&str>,
) -> Result<QualitySample, SampleError> {
    let port = metrics_listen_port(inbound_port).map_err(SampleError::InvalidPort)?;
    let body = fetch_debug_vars(port).await?;
    Ok(quality_from_vars(
        &body,
        inbound_tag,
        active_outbound_tag,
        Utc::now().timestamp_millis(),
    ))
}

/// Convenience wrapper using the inbound port offset for metrics listen address.
pub async fn sample_from_inbound_port(
    inbound_port: u16,
    inbound_tag: &str,
    active_outbound_tag: Option<&str>,
) -> Result<RuntimeMetricsSnapshot, SampleError> {
    sample_from_xray(
        metrics_listen_port(inbound_port).map_err(SampleError::InvalidPort)?,
        inbound_tag,
        active_outbound_tag,
    )
    .await
}

#[derive(Debug, thiserror::Error)]
pub enum SampleError {
    #[error("metrics HTTP request failed: {0}")]
    Http(#[from] reqwest::Error),
    #[error("{0}")]
    InvalidPort(proxy_core::ProxyError),
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const MOCK_VARS: &str = r#"{
        "stats": {
            "inbound": {
                "mixed-in": {
                    "uplink": 4096,
                    "downlink": 8192
                }
            },
            "outbound": {},
            "user": {}
        },
        "observatory": {
            "proxy-reality-1": {
                "alive": true,
                "delay": 42,
                "outboundTag": "proxy-reality-1"
            },
            "proxy-ws-1": {
                "alive": false,
                "delay": 999,
                "outboundTag": "proxy-ws-1"
            }
        }
    }"#;

    #[test]
    fn parse_inbound_traffic_maps_client_rx_tx() {
        let body: Value = serde_json::from_str(MOCK_VARS).unwrap();
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", None, 1_700_000_000_000);

        assert_eq!(snapshot.rx_bytes_total, 8192);
        assert_eq!(snapshot.tx_bytes_total, 4096);
        assert_eq!(snapshot.ping_ms, Some(42));
        assert_eq!(snapshot.source, MetricsSource::XrayStats);
        assert!(!snapshot.stale);
    }

    #[test]
    fn parse_prefers_active_outbound_for_ping() {
        let body: Value = json!({
            "observatory": {
                "proxy-reality-1": { "alive": true, "delay": 100 },
                "proxy-ws-1": { "alive": true, "delay": 50 }
            }
        });

        let snapshot = parse_xray_debug_vars(&body, "mixed-in", Some("proxy-ws-1"), 1);
        assert_eq!(snapshot.ping_ms, Some(50));
        assert_eq!(snapshot.source, MetricsSource::XrayObservatory);
    }

    #[test]
    fn parse_skips_dead_outbound_for_first_alive() {
        let body: Value = json!({
            "observatory": {
                "dead": { "alive": false, "delay": 10 },
                "alive": { "alive": true, "delay": 77 }
            }
        });

        let snapshot = parse_xray_debug_vars(&body, "mixed-in", None, 1);
        assert_eq!(snapshot.ping_ms, Some(77));
    }

    #[test]
    fn quality_alive_follows_the_active_outbound_and_ignores_missing_data() {
        let body = json!({
            "stats": { "inbound": { "mixed-in": { "uplink": 10, "downlink": 20 } } },
            "observatory": {
                "proxy-a": { "alive": false },
                "proxy-b": { "alive": true }
            }
        });
        let q = quality_from_vars(&body, "mixed-in", Some("proxy-a"), 5);
        assert_eq!(
            (q.alive, q.rx_bytes, q.tx_bytes, q.at_ms),
            (Some(false), 20, 10, 5)
        );
        assert_eq!(
            quality_from_vars(&body, "mixed-in", None, 0).alive,
            Some(true)
        );
        assert_eq!(
            quality_from_vars(&json!({ "observatory": {} }), "mixed-in", None, 0).alive,
            None
        );
        assert_eq!(
            quality_from_vars(&json!({}), "mixed-in", None, 0).alive,
            None
        );
    }

    #[test]
    fn should_sample_respects_foreground_and_background_intervals() {
        let now = 1_000_000_i64;
        assert!(!should_sample(Some(now - 1_000), now, true));
        assert!(should_sample(Some(now - 3_000), now, true));
        assert!(!should_sample(Some(now - 10_000), now, false));
        assert!(should_sample(Some(now - 20_000), now, false));
        assert!(should_sample(None, now, true));
    }

    #[test]
    fn record_sample_computes_bps_from_previous() {
        with_fresh_metrics_store(|| {
            begin_session("sess-1".to_string(), 500);
            record_sample(stats_sample(1_000, 1_000, 500));
            record_sample(stats_sample(4_000, 4_000, 2_000));

            let latest = current_snapshot(4_000);
            assert_eq!(latest.rx_bytes_total, 4_000);
            assert_eq!(latest.tx_bytes_total, 2_000);
            assert_eq!(latest.rx_bps, Some(1_000));
            assert_eq!(latest.tx_bps, Some(500));
            assert_eq!(latest.connected_since, Some(500));
            assert_eq!(latest.session_id.as_deref(), Some("sess-1"));
            assert_eq!(latest.seq, Some(2));
            assert_eq!(last_sample_ms(), Some(4_000));
        });
    }

    #[test]
    fn reset_session_clears_previous_numbers_and_history() {
        with_fresh_metrics_store(|| {
            begin_session("sess-1".to_string(), 1_000);
            record_sample(stats_sample(2_000, 10_000, 5_000));
            record_active_ping(Some(42), 2_000);

            reset_session();

            let (latest, samples) = history_snapshot(2_500);
            assert_eq!(latest.source, MetricsSource::Unavailable);
            assert_eq!(latest.rx_bytes_total, 0);
            assert_eq!(latest.tx_bytes_total, 0);
            assert_eq!(latest.ping_ms, None);
            assert!(latest.stale);
            assert!(samples.is_empty());
        });
    }

    #[test]
    fn active_ping_fallback_fills_missing_observatory_ping_and_clears_on_failure() {
        with_fresh_metrics_store(|| {
            begin_session("sess-relay".to_string(), 1_000);
            record_active_ping(Some(78), 2_000);
            record_sample(stats_sample(2_000, 500, 200));

            let latest = current_snapshot(2_500);
            assert_eq!(latest.ping_ms, Some(78));
            assert_eq!(latest.ping_sampled_at, Some(2_000));

            // Expired ping is stripped on read.
            let expired = current_snapshot(2_000 + PING_STALE_AFTER_MS as i64 + 1);
            assert_eq!(expired.ping_ms, None);

            // Failed probe clears cached ping immediately.
            record_active_ping(None, 5_000);
            record_sample(stats_sample(5_000, 900, 300));
            let after_fail = current_snapshot(5_000);
            assert_eq!(after_fail.ping_ms, None);
        });
    }

    #[test]
    fn record_sample_retains_the_newest_sixty_samples() {
        with_fresh_metrics_store(|| {
            begin_session("sess-ring".to_string(), 1);
            for index in 1..=65 {
                record_sample(stats_sample(index * 1_000, index as u64, 0));
            }

            let (_, samples) = history_snapshot(65_000);
            let retained: Vec<u64> = samples.into_iter().map(|s| s.rx_bytes_total).collect();
            assert_eq!(retained, (6..=65).collect::<Vec<_>>());
        });
    }

    #[test]
    fn current_snapshot_marks_stale_samples() {
        with_fresh_metrics_store(|| {
            let sampled_at = 1_700_000_000_000_i64;
            record_sample(stats_sample(sampled_at, 100, 20));

            let fresh = current_snapshot(sampled_at + 15_000);
            let stale = current_snapshot(sampled_at + 15_001);

            assert!(!fresh.stale);
            assert!(stale.stale);
            assert_eq!(stale.rx_bytes_total, 100);
            assert_eq!(stale.sampled_at, sampled_at);
        });
    }

    #[test]
    fn record_sample_skips_unavailable_reset() {
        with_fresh_metrics_store(|| {
            record_sample(stats_sample(1_000, 10_000, 5_000));
            let unavailable = RuntimeMetricsSnapshot {
                sampled_at: 4_000,
                ..empty_snapshot()
            };

            record_sample(unavailable);

            let latest = current_snapshot(4_000);
            assert_eq!(latest.source, MetricsSource::XrayStats);
            assert_eq!(latest.rx_bytes_total, 10_000);
            assert_eq!(latest.tx_bytes_total, 5_000);
            assert_eq!(last_sample_ms(), Some(1_000));
        });
    }

    fn stats_sample(
        sampled_at: i64,
        rx_bytes_total: u64,
        tx_bytes_total: u64,
    ) -> RuntimeMetricsSnapshot {
        RuntimeMetricsSnapshot {
            sampled_at,
            rx_bytes_total,
            tx_bytes_total,
            source: MetricsSource::XrayStats,
            stale: false,
            ..empty_snapshot()
        }
    }

    fn with_fresh_metrics_store(run: impl FnOnce()) {
        static STORE_TEST_LOCK: Mutex<()> = Mutex::new(());

        struct RestoreStore(Option<MetricsStoreInner>);
        impl Drop for RestoreStore {
            fn drop(&mut self) {
                if let Some(previous) = self.0.take() {
                    global().with_inner(|inner| *inner = previous);
                }
            }
        }

        let _lock = STORE_TEST_LOCK
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        let fresh = MetricsStore::new().inner.into_inner().expect("fresh store");
        let previous = global().with_inner(|inner| std::mem::replace(inner, fresh));
        let _restore = RestoreStore(Some(previous));
        run();
    }

    #[test]
    fn enrich_carries_forward_traffic_for_observatory_only() {
        let latest = RuntimeMetricsSnapshot {
            rx_bytes_total: 8_192,
            tx_bytes_total: 4_096,
            sampled_at: 1_000,
            source: MetricsSource::XrayStats,
            ..empty_snapshot()
        };
        let parsed = RuntimeMetricsSnapshot {
            ping_ms: Some(42),
            sampled_at: 4_000,
            source: MetricsSource::XrayObservatory,
            ..empty_snapshot()
        };

        let enriched = enrich_against_previous(parsed, &latest);
        assert_eq!(enriched.rx_bytes_total, 8_192);
        assert_eq!(enriched.tx_bytes_total, 4_096);
        assert_eq!(enriched.ping_ms, Some(42));
    }
}
