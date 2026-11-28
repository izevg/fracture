use std::fs;
use std::path::Path;

use chrono::Utc;
use proxy_core::{IpcResponse, StatusSnapshot};

use crate::actor::ServiceHandle;
use crate::telemetry::sampler;

/// Samples metrics using the cached status snapshot — never waits on the actor.
pub async fn handle_get_metrics(handle: &ServiceHandle) -> Vec<IpcResponse> {
    maybe_sample_from_snapshot(&handle.status(), true).await;
    let now_ms = Utc::now().timestamp_millis();
    vec![IpcResponse::Metrics {
        snapshot: sampler::current_snapshot(now_ms),
    }]
}

pub async fn maybe_sample_from_snapshot(snapshot: &StatusSnapshot, foreground: bool) {
    if !snapshot.engine.listening {
        return;
    }

    let now_ms = Utc::now().timestamp_millis();
    if !sampler::should_sample(sampler::last_sample_ms(), now_ms, foreground) {
        return;
    }

    let inbound_tag = crate::strategy::metrics_inbound_tag(snapshot.mode);
    let active_outbound = snapshot.engine.active_outbound.as_deref();
    match sampler::sample_from_inbound_port(snapshot.engine.port, inbound_tag, active_outbound)
        .await
    {
        Ok(sample) => sampler::record_sample(sample),
        Err(error) => {
            tracing::debug!(error = %error, "metrics sample skipped");
        }
    }
}

pub fn refresh_active_outbound(xray_config_path: &Path) -> Option<String> {
    infer_active_outbound_tag(xray_config_path)
}

fn infer_active_outbound_tag(config_path: &Path) -> Option<String> {
    let raw = fs::read_to_string(config_path).ok()?;
    let parsed: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let outbounds = parsed.get("outbounds")?.as_array()?;

    outbounds.iter().find_map(|outbound| {
        let tag = outbound.get("tag").and_then(|value| value.as_str())?.trim();
        let protocol = outbound
            .get("protocol")
            .and_then(|value| value.as_str())
            .unwrap_or("")
            .trim();
        if tag.is_empty() {
            return None;
        }
        if matches!(protocol, "freedom" | "blackhole" | "dns") {
            return None;
        }
        Some(tag.to_string())
    })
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
        assert_eq!(infer_active_outbound_tag(&path).as_deref(), Some("proxy-1"));
    }
}
