use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};

use chrono::Utc;
use proxy_core::state::status::new_boot_id;
use proxy_core::{
    apply_runtime_capability_gates, EngineStatus, ProxyStatus, ServiceStatus, StatusSnapshot,
};

fn process_boot_id() -> &'static str {
    static BOOT_ID: OnceLock<String> = OnceLock::new();
    BOOT_ID.get_or_init(new_boot_id)
}
use proxy_os::model::adapter::{ProxyStatusReport, SystemProxyAdapter};
use proxy_os::OsProxyError;

use crate::runtime::supervisor::{EngineState, XraySupervisor};
use crate::state::InnerState;

pub fn proxy_status_from_report(report: &ProxyStatusReport, manage_winhttp: bool) -> ProxyStatus {
    ProxyStatus {
        enabled: report.enabled,
        user_proxy_enabled: user_proxy_enabled_from_report(report),
        winhttp_enabled: manage_winhttp
            && report
                .winhttp_proxy
                .as_ref()
                .is_some_and(|layer| layer.enabled),
        last_error: None,
    }
}

fn user_proxy_enabled_from_report(report: &ProxyStatusReport) -> bool {
    if let Some(layer) = report.user_proxy.as_ref() {
        layer.enabled
    } else if report.winhttp_proxy.is_some() {
        false
    } else {
        report.enabled
    }
}

/// Builds a status snapshot from in-memory actor state. No OS or process I/O.
pub fn snapshot_from_memory(
    state: &InnerState,
    supervisor: &XraySupervisor,
    listening: bool,
    active_outbound: Option<String>,
    proxy: ProxyStatus,
) -> StatusSnapshot {
    let resolution = state.xray_engine.resolution();
    let xray_bin = resolution.path.to_string_lossy().into_owned();
    let xray_bin_found = resolution.found;
    let xray_searched_paths = if resolution.found {
        None
    } else {
        Some(
            resolution
                .searched
                .iter()
                .map(|path| path.display().to_string())
                .collect(),
        )
    };
    let xray_version = state.xray_engine.cached_version().map(str::to_owned);
    let mut subscription = state.config.subscription_metadata.clone();
    apply_runtime_capability_gates(&mut subscription.capabilities, xray_version.as_deref());
    let xray_bin_source =
        Some(crate::runtime::xray_resolver::source_label(resolution.source).to_string());
    let xray_last_error = if resolution.found {
        match supervisor.state {
            EngineState::Failed { .. } if supervisor.gave_up => state
                .last_error
                .as_ref()
                .map(|error| error.user_message.clone()),
            _ => None,
        }
    } else {
        Some(crate::runtime::xray_resolver::format_not_found_message(
            resolution,
        ))
    };

    let seq = state.status_seq.fetch_add(1, Ordering::Relaxed) + 1;
    let generated_at_ms = Utc::now().timestamp_millis().max(0) as u64;
    let running = supervisor.state.is_running();

    StatusSnapshot {
        service: ServiceStatus {
            state: supervisor.service_state(),
            last_error: state
                .last_error
                .as_ref()
                .map(|error| error.user_message.clone()),
            last_error_kind: state.last_error.as_ref().map(|error| error.kind),
            subscription,
            build: Some(proxy_core::build_info!()),
        },
        engine: EngineStatus {
            running,
            listening,
            port: state.config.local_port,
            active_outbound,
            last_error: xray_last_error,
            xray_bin: Some(xray_bin),
            xray_version,
            xray_bin_found,
            xray_searched_paths,
            xray_bin_source,
        },
        proxy,
        mode: state.config.connection_mode,
        tunnel: None,
        supported_modes: state.strategies().supported_modes().to_vec(),
        seq,
        generated_at_ms,
        boot_id: process_boot_id().to_string(),
        connect_method: state.connect_status,
    }
}

pub fn cached_proxy_status(state: &InnerState) -> ProxyStatus {
    ProxyStatus {
        enabled: state.proxy_enabled,
        user_proxy_enabled: state.proxy_enabled,
        winhttp_enabled: state.config.manage_winhttp && state.proxy_enabled,
        last_error: state
            .last_error
            .as_ref()
            .map(|error| error.user_message.clone()),
    }
}

pub async fn adapter_status(
    adapter: Arc<dyn SystemProxyAdapter>,
) -> Result<ProxyStatusReport, OsProxyError> {
    tokio::task::spawn_blocking(move || adapter.status())
        .await
        .unwrap_or_else(|_| {
            Err(OsProxyError::OperationFailed(
                "adapter status worker failed".into(),
            ))
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::AppConfig;

    #[test]
    fn snapshot_seq_increments_without_io() {
        let dir = tempfile::tempdir().expect("tempdir");
        let config_path = dir.path().join("config.toml");
        let engine = crate::runtime::engine::XrayEngine::new(
            dir.path().join("xray"),
            dir.path().join("xray-config.json"),
        );
        let state = InnerState::with_paths(
            AppConfig::default(),
            config_path,
            engine,
            dir.path().join("state"),
        );
        let supervisor = XraySupervisor::new(Default::default());
        let first = snapshot_from_memory(
            &state,
            &supervisor,
            false,
            None,
            cached_proxy_status(&state),
        );
        let second = snapshot_from_memory(
            &state,
            &supervisor,
            false,
            None,
            cached_proxy_status(&state),
        );
        assert!(second.seq > first.seq);
        assert!(!first.engine.running);
        assert_eq!(first.boot_id, second.boot_id);
        assert!(!first.boot_id.is_empty());
    }
}
