//! Xray `/debug/vars` metrics sampling with bounded ring history.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use chrono::Utc;
use proxy_core::telemetry::metrics::{
    BACKGROUND_SAMPLE_INTERVAL_MS, FOREGROUND_SAMPLE_INTERVAL_MS, METRICS_RING_CAPACITY,
};
use proxy_core::{
    compute_bps, is_stale, metrics_listen_port, parse_xray_debug_vars, MetricsSource,
    RuntimeMetricsSnapshot,
};
use serde::{Deserialize, Serialize};

use crate::connect::QualitySample;
use serde_json::Value;

const HTTP_TIMEOUT: Duration = Duration::from_secs(2);

static GLOBAL_STORE: OnceLock<MetricsStore> = OnceLock::new();
static PERSIST_PATH: OnceLock<PathBuf> = OnceLock::new();

const AGGREGATES_FILENAME: &str = "metrics_aggregates.json";

/// Thread-safe store for the latest metrics sample and ring history.
pub struct MetricsStore {
    inner: Mutex<MetricsStoreInner>,
}

struct MetricsStoreInner {
    ring: VecDeque<RuntimeMetricsSnapshot>,
    latest: RuntimeMetricsSnapshot,
    last_sample_ms: Option<i64>,
}

impl MetricsStore {
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(MetricsStoreInner {
                ring: VecDeque::with_capacity(METRICS_RING_CAPACITY),
                latest: empty_snapshot(),
                last_sample_ms: None,
            }),
        }
    }

    fn with_inner<R>(&self, f: impl FnOnce(&mut MetricsStoreInner) -> R) -> R {
        let mut guard = self.inner.lock().expect("metrics store mutex");
        f(&mut guard)
    }
}

impl Default for MetricsStore {
    fn default() -> Self {
        Self::new()
    }
}

fn empty_snapshot() -> RuntimeMetricsSnapshot {
    RuntimeMetricsSnapshot {
        ping_ms: None,
        rx_bytes_total: 0,
        tx_bytes_total: 0,
        rx_bps: None,
        tx_bps: None,
        sampled_at: 0,
        source: MetricsSource::Unavailable,
        stale: true,
    }
}

/// Returns the process-global metrics store.
pub fn global() -> &'static MetricsStore {
    GLOBAL_STORE.get_or_init(MetricsStore::new)
}

/// Configures aggregate persistence and hydrates any saved ring history.
pub fn configure_persistence(state_dir: &Path) {
    let path = state_dir.join(AGGREGATES_FILENAME);
    let _ = PERSIST_PATH.set(path.clone());
    hydrate_aggregates(&path);
}

/// Milliseconds of the most recently recorded sample, if any.
pub fn last_sample_ms() -> Option<i64> {
    global().with_inner(|inner| inner.last_sample_ms)
}

/// Returns whether enough time has passed since the last sample for the given mode.
pub fn should_sample(last_ms: Option<i64>, now_ms: i64, foreground: bool) -> bool {
    let interval = if foreground {
        FOREGROUND_SAMPLE_INTERVAL_MS
    } else {
        BACKGROUND_SAMPLE_INTERVAL_MS
    };
    let last = last_ms.unwrap_or(0);
    now_ms.saturating_sub(last) >= i64::try_from(interval).unwrap_or(i64::MAX)
}

/// Latest snapshot with [`is_stale`] applied for display.
pub fn current_snapshot(now_ms: i64) -> RuntimeMetricsSnapshot {
    global().with_inner(|inner| {
        let mut snapshot = inner.latest.clone();
        snapshot.stale = is_stale(snapshot.sampled_at, now_ms);
        snapshot
    })
}

/// Records a sample, computing bps from the previous entry and maintaining the ring buffer.
pub fn record_sample(snapshot: RuntimeMetricsSnapshot) {
    global().with_inner(|inner| {
        let enriched = enrich_against_previous(snapshot, &inner.latest);
        if !should_record_sample(&enriched) {
            return;
        }

        let mut with_rates = enriched.clone();

        if inner.latest.source != MetricsSource::Unavailable
            && inner.latest.sampled_at > 0
            && enriched.sampled_at > inner.latest.sampled_at
        {
            let delta_ms =
                u64::try_from(enriched.sampled_at - inner.latest.sampled_at).unwrap_or(u64::MAX);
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

        if inner.ring.len() >= METRICS_RING_CAPACITY {
            inner.ring.pop_front();
        }
        inner.ring.push_back(with_rates.clone());
        inner.latest = with_rates;
        inner.last_sample_ms = Some(enriched.sampled_at);

        if let Some(path) = PERSIST_PATH.get() {
            let _ = persist_aggregates(path, inner);
        }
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

#[derive(Debug, Serialize, Deserialize)]
struct PersistedAggregates {
    samples: Vec<RuntimeMetricsSnapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_sample_ms: Option<i64>,
}

fn persist_aggregates(path: &Path, inner: &MetricsStoreInner) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }

    let payload = PersistedAggregates {
        samples: inner.ring.iter().cloned().collect(),
        last_sample_ms: inner.last_sample_ms,
    };
    let json = serde_json::to_string(&payload).map_err(std::io::Error::other)?;
    std::fs::write(path, json)
}

fn hydrate_aggregates(path: &Path) {
    let Ok(raw) = std::fs::read_to_string(path) else {
        return;
    };
    let Ok(payload) = serde_json::from_str::<PersistedAggregates>(&raw) else {
        return;
    };

    global().with_inner(|inner| {
        inner.ring.clear();
        let start = payload.samples.len().saturating_sub(METRICS_RING_CAPACITY);
        for sample in payload.samples.into_iter().skip(start) {
            inner.ring.push_back(sample);
        }
        if let Some(latest) = inner.ring.back().cloned() {
            inner.latest = latest;
        }
        inner.last_sample_ms = payload.last_sample_ms;
    });
}

async fn fetch_debug_vars(metrics_port: u16) -> Result<Value, SampleError> {
    let url = format!(
        "http://{}:{metrics_port}/debug/vars",
        proxy_core::consts::net::LOOPBACK_HOST
    );
    let client = reqwest::Client::builder()
        .timeout(HTTP_TIMEOUT)
        .build()
        .map_err(SampleError::Http)?;
    client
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
            record_sample(stats_sample(1_000, 1_000, 500));

            record_sample(stats_sample(4_000, 4_000, 2_000));

            let latest = current_snapshot(4_000);
            assert_eq!(latest.rx_bytes_total, 4_000);
            assert_eq!(latest.tx_bytes_total, 2_000);
            assert_eq!(latest.rx_bps, Some(1_000));
            assert_eq!(latest.tx_bps, Some(500));
            assert_eq!(last_sample_ms(), Some(4_000));
        });
    }

    #[test]
    fn record_sample_retains_the_newest_sixty_samples() {
        with_fresh_metrics_store(|| {
            for index in 1..=65 {
                record_sample(stats_sample(index * 1_000, index as u64, 0));
            }

            let retained = global().with_inner(|inner| {
                inner
                    .ring
                    .iter()
                    .map(|sample| sample.rx_bytes_total)
                    .collect::<Vec<_>>()
            });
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

    #[test]
    fn persisted_aggregates_serde_roundtrip() {
        let payload = PersistedAggregates {
            samples: vec![
                RuntimeMetricsSnapshot {
                    rx_bytes_total: 1,
                    sampled_at: 1,
                    source: MetricsSource::XrayStats,
                    ..empty_snapshot()
                },
                RuntimeMetricsSnapshot {
                    rx_bytes_total: 2,
                    sampled_at: 2,
                    source: MetricsSource::XrayStats,
                    ..empty_snapshot()
                },
            ],
            last_sample_ms: Some(2),
        };
        let json = serde_json::to_string(&payload).unwrap();
        let decoded: PersistedAggregates = serde_json::from_str(&json).unwrap();
        assert_eq!(decoded.samples.len(), 2);
        assert_eq!(decoded.last_sample_ms, Some(2));
    }
}
