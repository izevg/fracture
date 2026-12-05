use std::fs;
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;

use chrono::Utc;
use proxy_core::{IpcResponse, StatusSnapshot};
use proxy_probe::ProbeEndpoint;
use tokio::sync::Mutex;

use crate::actor::ServiceHandle;
use crate::telemetry::sampler;

const ACTIVE_PING_TIMEOUT: Duration = Duration::from_secs(4);
static SAMPLE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn sample_lock() -> &'static Mutex<()> {
    SAMPLE_LOCK.get_or_init(|| Mutex::new(()))
}

/// Samples metrics using the cached status snapshot — never waits on the actor.
pub async fn handle_get_metrics(handle: &ServiceHandle) -> Vec<IpcResponse> {
    let status = handle.status();
    if !status.engine.listening {
        return vec![IpcResponse::Metrics {
            snapshot: sampler::empty_snapshot(),
        }];
    }
    maybe_sample_from_snapshot(&status, true).await;
    let now_ms = Utc::now().timestamp_millis();
    vec![IpcResponse::Metrics {
        snapshot: sampler::current_snapshot(now_ms),
    }]
}

/// Returns the latest snapshot and bounded ring history for chart seeding on Desktop.
pub async fn handle_get_metrics_history(handle: &ServiceHandle) -> Vec<IpcResponse> {
    let status = handle.status();
    if !status.engine.listening {
        return vec![IpcResponse::MetricsHistory {
            latest: sampler::empty_snapshot(),
            samples: Vec::new(),
        }];
    }
    maybe_sample_from_snapshot(&status, true).await;
    let now_ms = Utc::now().timestamp_millis();
    let (latest, samples) = sampler::history_snapshot(now_ms);
    vec![IpcResponse::MetricsHistory { latest, samples }]
}

pub async fn maybe_sample_from_snapshot(snapshot: &StatusSnapshot, foreground: bool) {
    if !snapshot.engine.listening {
        return;
    }

    let _guard = sample_lock().lock().await;
    if !sampler::should_sample_now(foreground) {
        return;
    }

    let now_ms = Utc::now().timestamp_millis();
    sampler::ensure_session(now_ms);

    let inbound_tag = crate::strategy::metrics_inbound_tag(snapshot.mode);
    let active_outbound = snapshot.engine.active_outbound.as_deref();
    match sampler::sample_from_inbound_port(snapshot.engine.port, inbound_tag, active_outbound)
        .await
    {
        Ok(mut sample) => {
            // Desktop relay sessions strip `burstObservatory`, and direct sessions can wait
            // up to 30s before the first observatory tick. Fall back to a gentle, paced
            // single HTTPS 204 probe through the live loopback inbound when ping is absent.
            if sample.ping_ms.is_none() && sampler::should_attempt_active_ping() {
                let endpoint = ProbeEndpoint::open(0, snapshot.engine.port);
                let measured = proxy_probe::probe_latency_ms(&endpoint, ACTIVE_PING_TIMEOUT).await;
                let ping_at = Utc::now().timestamp_millis();
                sampler::record_active_ping(measured, ping_at);
                if let Some(ms) = measured {
                    sample.ping_ms = Some(ms);
                    sample.ping_sampled_at = Some(ping_at);
                }
            }
            sampler::record_sample(sample);
        }
        Err(error) => {
            tracing::debug!(error = %error, "metrics sample skipped");
        }
    }
}

pub fn refresh_active_outbound(
    xray_config_path: &Path,
    preferred_tag: Option<&str>,
) -> Option<String> {
    infer_active_outbound_tag(xray_config_path, preferred_tag)
}

fn infer_active_outbound_tag(config_path: &Path, preferred_tag: Option<&str>) -> Option<String> {
    let raw = fs::read_to_string(config_path).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let outbounds = parsed.get("outbounds")?.as_array()?;

    let is_proxy_outbound = |outbound: &serde_json::Value| -> Option<String> {
        let tag = outbound.get("tag").and_then(|value| value.as_str())?.trim();
        let protocol = outbound
            .get("protocol")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim();
        if tag.is_empty() || matches!(protocol, "freedom" | "blackhole" | "dns") {
            return None;
        }
        Some(tag.to_string())
    };

    if let Some(wanted) = preferred_tag {
        if let Some(matched) = outbounds
            .iter()
            .filter_map(is_proxy_outbound)
            .find(|tag| tag == wanted)
        {
            return Some(matched);
        }
    }

    outbounds.iter().find_map(is_proxy_outbound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn infer_skips_freedom_and_picks_first_proxy() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("xray.json");
        fs::write(
            &path,
            r#"{"outbounds":[{"tag":"direct","protocol":"freedom"},{"tag":"proxy-1","protocol":"vless"}]}"#,
        )
        .expect("write");
        assert_eq!(
            infer_active_outbound_tag(&path, None).as_deref(),
            Some("proxy-1")
        );
    }

    #[test]
    fn infer_prefers_selected_profile_tag_over_first_outbound() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("xray.json");
        fs::write(
            &path,
            r#"{"outbounds":[{"tag":"proxy-1","protocol":"vless"},{"tag":"proxy-2","protocol":"vless"}]}"#,
        )
        .expect("write");
        assert_eq!(
            infer_active_outbound_tag(&path, Some("proxy-2")).as_deref(),
            Some("proxy-2")
        );
    }
}
