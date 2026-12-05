//! Parsing helpers for Xray `/debug/vars` telemetry payloads.

use serde_json::Value;

use crate::telemetry::metrics::{MetricsSource, RuntimeMetricsSnapshot};

/// Parses `/debug/vars` JSON into a metrics snapshot (no network I/O).
pub fn parse_xray_debug_vars(
    body: &Value,
    inbound_tag: &str,
    active_outbound_tag: Option<&str>,
    sampled_at: i64,
) -> RuntimeMetricsSnapshot {
    let stats = body.get("stats");
    let (rx_bytes_total, tx_bytes_total, has_traffic) = stats
        .map(|value| parse_inbound_traffic(value, inbound_tag))
        .unwrap_or((0, 0, false));

    let ping_ms =
        observatory_section(body).and_then(|value| pick_ping_ms(value, active_outbound_tag));

    let source = if has_traffic {
        MetricsSource::XrayStats
    } else if ping_ms.is_some() {
        MetricsSource::XrayObservatory
    } else {
        MetricsSource::Unavailable
    };

    RuntimeMetricsSnapshot {
        ping_ms,
        ping_sampled_at: ping_ms.map(|_| sampled_at),
        rx_bytes_total,
        tx_bytes_total,
        rx_bps: None,
        tx_bps: None,
        sampled_at,
        source,
        stale: false,
        connected_since: None,
        session_id: None,
        seq: None,
    }
}

fn observatory_section(body: &Value) -> Option<&Value> {
    body.get("observatory")
        .or_else(|| body.get("burstObservatory"))
}

fn parse_inbound_traffic(stats: &Value, inbound_tag: &str) -> (u64, u64, bool) {
    let nested = stats.get("inbound").and_then(Value::as_object);
    if let Some(inbound) = nested {
        if let Some(tag_stats) = inbound.get(inbound_tag) {
            if let Some((mut rx, mut tx, has_counters)) = parse_nested_tag_traffic(tag_stats) {
                // Desktop TUN runs both `tun-in` and `mixed-in`; include loopback mixed traffic.
                if inbound_tag == crate::consts::net::TUNNEL_INBOUND_TAG {
                    if let Some(mixed) = inbound.get(crate::consts::net::MIXED_INBOUND_TAG) {
                        if let Some((m_rx, m_tx, m_has)) = parse_nested_tag_traffic(mixed) {
                            if m_has {
                                rx = rx.saturating_add(m_rx);
                                tx = tx.saturating_add(m_tx);
                            }
                        }
                    }
                }
                return (rx, tx, has_counters);
            }
        }

        let mut rx_total = 0u64;
        let mut tx_total = 0u64;
        let mut found_any = false;
        for tag_stats in inbound.values() {
            if let Some((rx, tx, has_counters)) = parse_nested_tag_traffic(tag_stats) {
                if has_counters {
                    rx_total = rx_total.saturating_add(rx);
                    tx_total = tx_total.saturating_add(tx);
                    found_any = true;
                }
            }
        }
        if found_any {
            return (rx_total, tx_total, true);
        }
    }

    let Some(flat) = stats.as_object() else {
        return (0, 0, false);
    };

    let rx_key = format!("inbound>>>{inbound_tag}>>>traffic>>>downlink");
    let tx_key = format!("inbound>>>{inbound_tag}>>>traffic>>>uplink");
    let rx = counter_value(flat.get(&rx_key));
    let tx = counter_value(flat.get(&tx_key));
    if flat.contains_key(&rx_key) || flat.contains_key(&tx_key) {
        return (rx, tx, true);
    }

    let mut rx_total = 0u64;
    let mut tx_total = 0u64;
    let mut found_any = false;
    for (key, value) in flat {
        if !key.starts_with("inbound>>>") || !key.contains(">>>traffic>>>") {
            continue;
        }
        if key.ends_with(">>>downlink") {
            rx_total = rx_total.saturating_add(counter_value(Some(value)));
            found_any = true;
        } else if key.ends_with(">>>uplink") {
            tx_total = tx_total.saturating_add(counter_value(Some(value)));
            found_any = true;
        }
    }

    if found_any {
        (rx_total, tx_total, true)
    } else {
        (0, 0, false)
    }
}

fn counter_value(value: Option<&Value>) -> u64 {
    value.and_then(parse_counter_value).unwrap_or(0)
}

fn parse_counter_value(counter: &Value) -> Option<u64> {
    counter
        .as_u64()
        .or_else(|| counter.as_i64().map(|raw| raw.max(0) as u64))
        .or_else(|| counter.as_str().and_then(|raw| raw.parse::<u64>().ok()))
        .or_else(|| {
            counter
                .as_object()
                .and_then(|object| object.get("value"))
                .and_then(parse_counter_value)
        })
}

fn parse_nested_tag_traffic(tag_stats: &Value) -> Option<(u64, u64, bool)> {
    let traffic = tag_stats.get("traffic");
    let downlink = tag_stats
        .get("downlink")
        .or_else(|| traffic.and_then(|entry| entry.get("downlink")));
    let uplink = tag_stats
        .get("uplink")
        .or_else(|| traffic.and_then(|entry| entry.get("uplink")));

    let has_counters = downlink.is_some() || uplink.is_some();
    if !has_counters {
        return None;
    }

    Some((counter_value(downlink), counter_value(uplink), true))
}

fn entry_is_alive(status: &Value) -> bool {
    status.get("alive").and_then(Value::as_bool).unwrap_or(true)
}

fn pick_ping_ms(observatory: &Value, active_outbound_tag: Option<&str>) -> Option<u32> {
    let entries = observatory.as_object()?;

    if let Some(tag) = active_outbound_tag {
        if let Some(status) = entries.get(tag) {
            if entry_is_alive(status) {
                if let Some(delay) = parse_delay(status) {
                    return Some(delay);
                }
            }
            // Active outbound is explicitly dead: never report its stale delay
            // or substitute an unrelated outbound's ping.
            if status.get("alive").and_then(Value::as_bool) == Some(false) {
                return None;
            }
        }
    }

    for status in entries.values() {
        if entry_is_alive(status) {
            if let Some(delay) = parse_delay(status) {
                return Some(delay);
            }
        }
    }

    None
}

fn parse_delay(status: &Value) -> Option<u32> {
    let delay_ms = status.get("delay")?.as_i64()?;
    if delay_ms <= 0 {
        return None;
    }
    u32::try_from(delay_ms).ok()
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
    fn parses_burst_observatory_for_ping() {
        let body = json!({
            "burstObservatory": {
                "proxy-xhttp-1": { "alive": true, "delay": 88 }
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", Some("proxy-xhttp-1"), 1);
        assert_eq!(snapshot.ping_ms, Some(88));
        assert_eq!(snapshot.source, MetricsSource::XrayObservatory);
    }

    #[test]
    fn ping_prefers_active_outbound_among_several_observed() {
        let body = json!({
            "burstObservatory": {
                "proxy-reality-1": { "alive": true, "delay": 900 },
                "proxy-ws-2": { "alive": true, "delay": 40 }
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", Some("proxy-reality-1"), 2);
        assert_eq!(snapshot.ping_ms, Some(900));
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

    #[test]
    fn dead_active_outbound_never_reports_stale_delay() {
        let body = json!({
            "burstObservatory": {
                "proxy-reality-1": { "alive": false, "delay": 999 },
                "proxy-ws-2": { "alive": true, "delay": 45 }
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", Some("proxy-reality-1"), 2);
        assert_eq!(snapshot.ping_ms, None);
        assert_eq!(snapshot.ping_sampled_at, None);
    }

    #[test]
    fn all_dead_outbounds_return_none_ping() {
        let body = json!({
            "observatory": {
                "proxy-1": { "alive": false, "delay": 120 },
                "proxy-2": { "alive": false, "delay": 80 }
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "mixed-in", None, 2);
        assert_eq!(snapshot.ping_ms, None);
    }

    #[test]
    fn tun_inbound_sums_mixed_in_traffic_when_both_exist() {
        let body = json!({
            "stats": {
                "inbound": {
                    "tun-in": { "downlink": 1_000, "uplink": 400 },
                    "mixed-in": { "downlink": 250, "uplink": 50 }
                }
            }
        });
        let snapshot = parse_xray_debug_vars(&body, "tun-in", None, 1);
        assert_eq!(snapshot.rx_bytes_total, 1_250);
        assert_eq!(snapshot.tx_bytes_total, 450);
    }
}
