//! Builds Xray config from cached links, writes it atomically, and restarts the engine.
//! No network I/O lives here.

use std::{fs, path::Path};

use proxy_core::xray::config::XrayBuildResult;
use proxy_core::xray::staleness::{stale_config_reasons, StaleConfigReason};
use proxy_core::{BypassEntry, ProxyError, TransportTuningConfig, WhitelistEntry, XrayBuildInput};
use serde_json::{json, Value};

use super::cache;
use crate::config::writer::ConfigWriter;
use crate::error::config_writer_error;
use crate::state::InnerState;
use crate::strategy::XrayRuntime;

fn inject_xray_log_settings(config: &mut Value, error_path: &Path) {
    let error_str = error_path.to_string_lossy().into_owned();

    if let Some(root) = config.as_object_mut() {
        let log_entry = root
            .entry("log")
            .or_insert_with(|| json!({ "loglevel": "info" }));
        if let Some(log_obj) = log_entry.as_object_mut() {
            // `info` logs every connection and grows without bound; keep warnings and up.
            if log_obj
                .get("loglevel")
                .and_then(Value::as_str)
                .is_none_or(|level| level == "info")
            {
                log_obj.insert("loglevel".to_string(), json!("warning"));
            }
            log_obj.insert("error".to_string(), json!(error_str));
        }
    }
}

pub(crate) fn config_ready_for_apply(mut config: Value, error_path: &Path) -> Value {
    inject_xray_log_settings(&mut config, error_path);
    config
}

/// Returns true when the on-disk Xray JSON is missing telemetry hooks required for metrics IPC.
pub fn xray_config_lacks_telemetry(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return true;
    };
    let Ok(value) = serde_json::from_str::<Value>(&content) else {
        return true;
    };

    let stats_enabled = value
        .pointer("/policy/system/statsInboundUplink")
        .and_then(Value::as_bool)
        == Some(true)
        && value
            .pointer("/policy/system/statsInboundDownlink")
            .and_then(Value::as_bool)
            == Some(true);

    value.get("metrics").is_none() || value.get("stats").is_none() || !stats_enabled
}

/// True when the on-disk Xray JSON still carries the tunnel inbound of a previous tunnel session.
pub fn xray_config_has_tun_inbound(path: &Path) -> bool {
    let Ok(content) = fs::read_to_string(path) else {
        return false;
    };
    let Ok(value) = serde_json::from_str::<Value>(&content) else {
        return false;
    };
    let tun_tag = crate::strategy::metrics_inbound_tag(proxy_core::ConnectionMode::Tunnel);
    value
        .get("inbounds")
        .and_then(Value::as_array)
        .is_some_and(|inbounds| {
            inbounds
                .iter()
                .any(|inbound| inbound.get("tag").and_then(Value::as_str) == Some(tun_tag))
        })
}

/// Stale-config verdict for the on-disk Xray JSON (read off the async runtime).
/// A missing or unparsable file yields no reasons: there is nothing to run.
pub async fn stale_disk_config_reasons(path: &Path) -> Vec<StaleConfigReason> {
    let path = path.to_path_buf();
    tokio::task::spawn_blocking(move || {
        let value = fs::read_to_string(&path)
            .ok()
            .and_then(|content| serde_json::from_str::<Value>(&content).ok())?;
        Some(stale_config_reasons(&value))
    })
    .await
    .ok()
    .flatten()
    .unwrap_or_default()
}

pub(crate) fn xray_build_input<'a>(
    transport_tuning: &TransportTuningConfig,
    port: u16,
    links: Vec<String>,
    whitelist: &'a [WhitelistEntry],
    bypass: &'a [BypassEntry],
    selected_profile_tag: Option<&'a str>,
    runtime: &'a XrayRuntime,
) -> XrayBuildInput<'a> {
    XrayBuildInput {
        port,
        links,
        whitelist,
        bypass,
        inbound_profile: runtime.profile.clone(),
        transport_tuning: transport_tuning.clone(),
        selected_profile_tag,
        bind_interface: runtime.bind_interface.as_deref(),
        connect_overlay: runtime
            .connect_overlay
            .as_ref()
            .map(crate::connect::ActiveOverlay::target),
    }
}

/// Builds Xray config from `links` and the current app config without persisting (preview).
pub fn build_xray_config_from_links(
    state: &InnerState,
    links: &[String],
    transport_tuning_override: Option<&TransportTuningConfig>,
) -> Result<XrayBuildResult, ProxyError> {
    let tuning = transport_tuning_override.unwrap_or(&state.config.transport_tuning);
    let input = xray_build_input(
        tuning,
        state.config.local_port,
        links.to_vec(),
        &state.config.whitelist,
        &state.config.bypass,
        state.config.selected_profile_tag.as_deref(),
        &state.xray_runtime,
    );
    proxy_core::xray::config::build_xray_config_with_server_auto(
        &input,
        cache::server_auto_for(state, links),
    )
}

/// Rebuilds Xray config from the cached subscription and applies it atomically.
pub async fn regenerate_xray_config(state: &mut InnerState) -> Result<XrayBuildResult, ProxyError> {
    let links = cache::ensure_links(state).await?;
    regenerate_xray_config_with_rules(
        state,
        &links,
        state.config.local_port,
        &state.config.whitelist,
        &state.config.bypass,
        &state.config.transport_tuning,
        state.config.selected_profile_tag.as_deref(),
    )
    .await
}

/// Rebuilds Xray config using explicit port and rules before persisting app config changes.
pub async fn regenerate_xray_config_with_rules(
    state: &InnerState,
    links: &[String],
    port: u16,
    whitelist: &[WhitelistEntry],
    bypass: &[BypassEntry],
    transport_tuning: &TransportTuningConfig,
    selected_profile_tag: Option<&str>,
) -> Result<XrayBuildResult, ProxyError> {
    let input = xray_build_input(
        transport_tuning,
        port,
        links.to_vec(),
        whitelist,
        bypass,
        selected_profile_tag,
        &state.xray_runtime,
    );
    let build_result = proxy_core::xray::config::build_xray_config_with_server_auto(
        &input,
        cache::server_auto_for(state, links),
    )?;
    write_config(state, build_result.config.clone()).await?;
    Ok(build_result)
}

/// Validates and atomically replaces the on-disk Xray config.
pub(super) async fn write_config(state: &InnerState, config: Value) -> Result<(), ProxyError> {
    let writer = ConfigWriter::new(state.xray_config_path.clone());
    writer
        .apply_json_async(
            state.xray_engine.xray_bin().to_path_buf(),
            state.xray_engine.resolution().clone(),
            config_ready_for_apply(config, &state.xray_error_log_path),
        )
        .await
        .map_err(config_writer_error)
}

#[cfg(test)]
mod log_settings_tests {
    use super::*;

    #[test]
    fn info_is_lowered_to_warning_and_error_path_is_set() {
        let error_path = Path::new("instance-logs").join("xray-error.log");

        let config = config_ready_for_apply(json!({ "log": { "loglevel": "info" } }), &error_path);

        assert_eq!(config["log"]["loglevel"], "warning");
        assert_eq!(
            config["log"]["error"],
            error_path.to_string_lossy().as_ref()
        );
    }

    #[test]
    fn explicit_debug_level_is_kept() {
        let config = config_ready_for_apply(
            json!({ "log": { "loglevel": "debug" } }),
            Path::new("xray-error.log"),
        );
        assert_eq!(config["log"]["loglevel"], "debug");
    }
}
