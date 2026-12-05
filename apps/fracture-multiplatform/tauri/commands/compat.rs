//! Compatibility fallbacks for desktop runtimes where newer IPC commands
//! are temporarily unavailable (service restart / version skew).

use std::fs;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use proxy_core::{
    compute_bps, infer_log_level, is_stale, metrics_listen_port, parse_xray_debug_vars,
    redact_log_message, ConnectionMode, LogEvent, LogLevel, LogSource, LogTailResponse,
    MetricsSource, RuntimeMetricsSnapshot, XrayInboundProfile,
};
use proxy_ipc::paths::product::default_log_dir;
use serde_json::Value;

const XRAY_ERROR_LOG_FILENAME: &str = "xray-error.log";
const MAX_LOG_EVENTS: usize = 2_000;
const MAX_INGEST_BYTES: u64 = 128 * 1024;
const METRICS_HTTP_TIMEOUT: Duration = Duration::from_secs(2);

static LOG_BUFFER: OnceLock<Mutex<CompatLogBuffer>> = OnceLock::new();
static METRICS_CACHE: OnceLock<Mutex<Option<RuntimeMetricsSnapshot>>> = OnceLock::new();

struct CompatLogBuffer {
    events: Vec<LogEvent>,
    next_id: u64,
    xray_offset: u64,
}

impl CompatLogBuffer {
    fn new() -> Self {
        Self {
            events: Vec::with_capacity(MAX_LOG_EVENTS),
            next_id: 1,
            xray_offset: 0,
        }
    }

    fn ingest_xray_file(&mut self, path: &Path) {
        let mut file = match fs::File::open(path) {
            Ok(file) => file,
            Err(_) => return,
        };

        let file_len = match file.metadata() {
            Ok(metadata) => metadata.len(),
            Err(_) => return,
        };

        if file_len < self.xray_offset {
            self.xray_offset = 0;
        }
        if self.xray_offset >= file_len {
            return;
        }

        if file.seek(SeekFrom::Start(self.xray_offset)).is_err() {
            return;
        }

        let unread = file_len.saturating_sub(self.xray_offset);
        let mut reader = file.take(unread.min(MAX_INGEST_BYTES));
        let mut chunk = Vec::new();
        if reader.read_to_end(&mut chunk).is_err() || chunk.is_empty() {
            return;
        }

        let Some(consumed) = chunk
            .iter()
            .rposition(|byte| *byte == b'\n')
            .map(|index| index + 1)
        else {
            return;
        };

        for line in String::from_utf8_lossy(&chunk[..consumed]).lines() {
            if line.trim().is_empty() {
                continue;
            }
            self.push_event(LogSource::Xray, line);
        }

        self.xray_offset = self.xray_offset.saturating_add(consumed as u64);
    }

    fn push_event(&mut self, source: LogSource, line: &str) {
        let event = LogEvent {
            id: self.next_id,
            timestamp_ms: now_ms(),
            level: infer_log_level(line),
            source,
            message: redact_log_message(line),
        };
        self.next_id = self.next_id.saturating_add(1);
        if self.events.len() >= MAX_LOG_EVENTS {
            self.events.remove(0);
        }
        self.events.push(event);
    }
}

fn log_buffer() -> &'static Mutex<CompatLogBuffer> {
    LOG_BUFFER.get_or_init(|| Mutex::new(CompatLogBuffer::new()))
}

fn metrics_cache() -> &'static Mutex<Option<RuntimeMetricsSnapshot>> {
    METRICS_CACHE.get_or_init(|| Mutex::new(None))
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|value| i64::try_from(value.as_millis()).ok())
        .unwrap_or_default()
}

pub fn tail_logs_from_disk(
    after_id: Option<u64>,
    limit: Option<u32>,
    sources: Option<Vec<LogSource>>,
    levels: Option<Vec<LogLevel>>,
) -> LogTailResponse {
    let xray_log_path = default_log_dir().join(XRAY_ERROR_LOG_FILENAME);
    let mut guard = log_buffer().lock().expect("compat log buffer lock");
    guard.ingest_xray_file(&xray_log_path);

    let after_id = after_id.unwrap_or(0);
    let limit = limit.unwrap_or(200).clamp(1, 500) as usize;

    let events = guard
        .events
        .iter()
        .filter(|event| event.id > after_id)
        .filter(|event| matches_source(event, sources.as_deref()))
        .filter(|event| matches_level(event, levels.as_deref()))
        .cloned()
        .collect::<Vec<_>>();

    let start = events.len().saturating_sub(limit);
    let events = events[start..].to_vec();
    let next_cursor = events.last().map(|event| event.id);

    LogTailResponse {
        events,
        next_cursor,
    }
}

pub fn reset_metrics_cache() {
    if let Ok(mut cache) = metrics_cache().lock() {
        *cache = None;
    }
}

pub async fn sample_metrics_from_xray(
    local_port: u16,
    mode: ConnectionMode,
    active_outbound_tag: Option<&str>,
) -> Result<RuntimeMetricsSnapshot, String> {
    let metrics_port = metrics_listen_port(local_port).map_err(|error| error.user_message)?;
    let url = format!("http://127.0.0.1:{metrics_port}/debug/vars");

    let client = reqwest::Client::builder()
        .timeout(METRICS_HTTP_TIMEOUT)
        .no_proxy()
        .build()
        .map_err(|error| format!("Could not initialize metrics client: {error}"))?;

    let body: Value = client
        .get(url)
        .send()
        .await
        .map_err(|error| format!("Could not fetch Xray metrics endpoint: {error}"))?
        .json()
        .await
        .map_err(|error| format!("Could not parse Xray metrics response: {error}"))?;

    let inbound_tag = match mode {
        ConnectionMode::Proxy => XrayInboundProfile::DesktopMixed.inbound_tag(),
        ConnectionMode::Tunnel => proxy_core::consts::net::TUNNEL_INBOUND_TAG,
    };
    let now = now_ms();
    let mut snapshot = parse_xray_debug_vars(&body, inbound_tag, active_outbound_tag, now);

    let mut cache = metrics_cache().lock().expect("compat metrics cache lock");

    if snapshot.source == MetricsSource::Unavailable {
        if let Some(previous) = cache.as_ref() {
            let mut retained = previous.clone();
            retained.stale = is_stale(retained.sampled_at, now);
            return Ok(retained);
        }
    }

    if let Some(previous) = cache.as_ref() {
        if snapshot.source != MetricsSource::XrayStats
            && snapshot.rx_bytes_total == 0
            && snapshot.tx_bytes_total == 0
            && previous.source != MetricsSource::Unavailable
        {
            snapshot.rx_bytes_total = previous.rx_bytes_total;
            snapshot.tx_bytes_total = previous.tx_bytes_total;
        }

        if snapshot.sampled_at > previous.sampled_at
            && snapshot.rx_bytes_total >= previous.rx_bytes_total
            && snapshot.tx_bytes_total >= previous.tx_bytes_total
        {
            let delta_ms =
                u64::try_from(snapshot.sampled_at - previous.sampled_at).unwrap_or(u64::MAX);
            snapshot.rx_bps = compute_bps(
                snapshot
                    .rx_bytes_total
                    .saturating_sub(previous.rx_bytes_total),
                delta_ms,
            );
            snapshot.tx_bps = compute_bps(
                snapshot
                    .tx_bytes_total
                    .saturating_sub(previous.tx_bytes_total),
                delta_ms,
            );
        }
    }

    snapshot.stale = false;
    *cache = Some(snapshot.clone());
    Ok(snapshot)
}

fn matches_source(event: &LogEvent, sources: Option<&[LogSource]>) -> bool {
    match sources {
        Some(list) if !list.is_empty() => list.contains(&event.source),
        _ => true,
    }
}

fn matches_level(event: &LogEvent, levels: Option<&[LogLevel]>) -> bool {
    match levels {
        Some(list) if !list.is_empty() => list.contains(&event.level),
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_nested_stats_shape() {
        let body = json!({
            "stats": {
                "inbound": {
                    "mixed-in": { "downlink": 1200, "uplink": 300 }
                }
            },
            "observatory": {
                "proxy-reality-1": { "alive": true, "delay": 42 }
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", Some("proxy-reality-1"), 1);
        assert_eq!(snapshot.rx_bytes_total, 1200);
        assert_eq!(snapshot.tx_bytes_total, 300);
        assert_eq!(snapshot.ping_ms, Some(42));
        assert_eq!(snapshot.source, MetricsSource::XrayStats);
    }

    #[test]
    fn parses_flat_stats_shape() {
        let body = json!({
            "stats": {
                "inbound>>>mixed-in>>>traffic>>>downlink": 2048,
                "inbound>>>mixed-in>>>traffic>>>uplink": 1024
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", None, 1);
        assert_eq!(snapshot.rx_bytes_total, 2048);
        assert_eq!(snapshot.tx_bytes_total, 1024);
        assert_eq!(snapshot.source, MetricsSource::XrayStats);
    }

    #[test]
    fn parses_nested_stats_traffic_object_shape() {
        let body = json!({
            "stats": {
                "inbound": {
                    (proxy_core::consts::net::TUNNEL_INBOUND_TAG): {
                        "traffic": {
                            "downlink": { "value": 5000 },
                            "uplink": { "value": 2500 }
                        }
                    }
                }
            }
        });
        let snapshot =
            parse_xray_debug_vars(&body, proxy_core::consts::net::TUNNEL_INBOUND_TAG, None, 1);
        assert_eq!(snapshot.rx_bytes_total, 5000);
        assert_eq!(snapshot.tx_bytes_total, 2500);
        assert_eq!(snapshot.source, MetricsSource::XrayStats);
    }

    #[test]
    fn parses_flat_stats_by_aggregating_all_inbounds_when_tag_changed() {
        let body = json!({
            "stats": {
                "inbound>>>tun-in>>>traffic>>>downlink": 100,
                "inbound>>>tun-in>>>traffic>>>uplink": 40,
                "inbound>>>mixed-in-v2>>>traffic>>>downlink": 50,
                "inbound>>>mixed-in-v2>>>traffic>>>uplink": 10
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", None, 1);
        assert_eq!(snapshot.rx_bytes_total, 150);
        assert_eq!(snapshot.tx_bytes_total, 50);
        assert_eq!(snapshot.source, MetricsSource::XrayStats);
    }
}
