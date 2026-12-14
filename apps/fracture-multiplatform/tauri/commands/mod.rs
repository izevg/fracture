//! Tauri invoke commands backed by the Fracture IPC client.

pub mod compat;
pub mod health;
pub mod macos_update;
pub mod permissions;

use proxy_core::profile::features::SubscriptionCapabilities;
use proxy_core::telemetry::paths::TransportPathsSnapshot;
use proxy_core::{
    AppConfig, BypassEntry, ConnectionMode, IpcCommand, IpcErrorKind, IpcResponse, MetricsSource,
    RuntimeMetricsSnapshot, SubscriptionMetadata, SubscriptionSource, WhitelistEntry,
};
use proxy_ipc::paths::product::default_log_dir;

#[cfg(target_os = "windows")]
use proxy_ipc::paths::product::current_user_state_dir;
use tauri::{AppHandle, Emitter};

use crate::ipc::{expect_ok, extract_response, ipc_call, ipc_subscription_call, TrayError};
use crate::macos::service;
use crate::types::{ApplySummary, RulesView, StatusView, SubscriptionResult};

#[derive(serde::Serialize)]
pub struct XrayConfigPreviewView {
    pub config: serde_json::Value,
    pub capabilities: SubscriptionCapabilities,
    pub selected_profile_tag: Option<String>,
}

#[tauri::command]
pub async fn get_status() -> Result<StatusView, String> {
    let mut snapshot = get_status_snapshot()
        .await
        .map_err(TrayError::into_message)?;
    if wants_user_proxy_layer(snapshot.mode) {
        enrich_current_user_proxy_status(&mut snapshot);
    }
    Ok(StatusView::from_snapshot(snapshot))
}

async fn get_status_snapshot() -> Result<proxy_core::StatusSnapshot, TrayError> {
    let responses = ipc_call(IpcCommand::GetStatus).await?;
    extract_response(&responses, |response| match response {
        IpcResponse::Status { snapshot } => Some(snapshot.clone()),
        _ => None,
    })
}

#[tauri::command]
pub async fn connect(
    app: tauri::AppHandle,
    allow_relay_fallback: Option<bool>,
    preferred_binding_id: Option<String>,
) -> Result<(), String> {
    let _lease = connection_lease(&app)?;
    connect_with_existing_lease_and_path(app, allow_relay_fallback, preferred_binding_id).await
}

pub(crate) fn connection_lease(
    app: &AppHandle,
) -> Result<tokio::sync::OwnedSemaphorePermit, String> {
    crate::update::connection_lease(app)
        .map_err(|_| "Дождитесь завершения обновления и повторите.".into())
}

pub(crate) async fn connect_with_existing_lease(
    app: AppHandle,
    allow_relay_fallback: Option<bool>,
) -> Result<(), String> {
    connect_with_existing_lease_and_path(app, allow_relay_fallback, None).await
}

pub(crate) async fn connect_with_existing_lease_and_path(
    app: AppHandle,
    allow_relay_fallback: Option<bool>,
    preferred_binding_id: Option<String>,
) -> Result<(), String> {
    let preferred_binding_id = preferred_binding_id
        .map(|id| id.trim().to_owned())
        .filter(|id| !id.is_empty() && id != "direct");
    // `mode: None`: the service starts the persisted `AppConfig.connection_mode` and never
    // rewrites it. Unsupported modes come back as a typed error with nothing started.
    let allow_relay_fallback = if preferred_binding_id.is_some() {
        true
    } else {
        match allow_relay_fallback {
            Some(allowed) => allowed,
            None => match crate::relay_preferences::get_allow_relay_fallback(app).await {
                Ok(allowed) => allowed,
                Err(error) => {
                    log::warn!("[fracture] relay preference unavailable: {error}");
                    false
                }
            },
        }
    };
    let responses = ipc_call(IpcCommand::Connect {
        mode: None,
        allow_relay_fallback: allow_relay_fallback.then_some(true),
        preferred_binding_id,
    })
    .await
    .map_err(TrayError::into_message)?;
    expect_ok(&responses).map_err(TrayError::into_message)?;

    if let Err(error) = enable_current_user_proxy().await {
        let _ = ipc_call(IpcCommand::DisableProxy).await;
        return Err(error);
    }

    Ok(())
}

#[tauri::command]
pub async fn disable_proxy(app: AppHandle) -> Result<(), String> {
    let _lease = connection_lease(&app)?;
    disable_proxy_with_existing_lease().await
}

pub(crate) async fn disable_proxy_with_existing_lease() -> Result<(), String> {
    let ipc_result = match ipc_call(IpcCommand::DisableProxy).await {
        Ok(responses) => expect_ok(&responses),
        Err(error) => Err(error),
    };
    finish_disable_proxy(
        ipc_result,
        disable_current_user_proxy,
        disable_owned_current_user_proxy,
    )
    .await
}

async fn finish_disable_proxy<F, FutF, G, FutG>(
    ipc_result: Result<(), TrayError>,
    disable_user: F,
    disable_owned_user: G,
) -> Result<(), String>
where
    F: FnOnce() -> FutF,
    FutF: std::future::Future<Output = Result<(), String>>,
    G: FnOnce() -> FutG,
    FutG: std::future::Future<Output = Result<(), String>>,
{
    match ipc_result {
        Ok(()) => disable_user().await,
        Err(error) if error.is_service_unavailable() => {
            // Service is unreachable; still restore Fracture-owned HKCU proxy so the user
            // regains network access, while preserving both the IPC and any cleanup failure.
            let ipc_message = error.into_message();
            match disable_owned_user().await {
                Ok(()) => Err(ipc_message),
                Err(cleanup_error) => Err(format!(
                    "{ipc_message} (offline user proxy cleanup also failed: {cleanup_error})"
                )),
            }
        }
        Err(error) => Err(error.into_message()),
    }
}

#[tauri::command]
pub async fn restart_engine(app: AppHandle) -> Result<(), String> {
    let _lease = connection_lease(&app)?;
    let responses = ipc_call(IpcCommand::RestartEngine)
        .await
        .map_err(TrayError::into_message)?;
    expect_ok(&responses).map_err(TrayError::into_message)
}

#[tauri::command]
pub async fn get_config() -> Result<AppConfig, String> {
    let responses = ipc_call(IpcCommand::GetConfig)
        .await
        .map_err(TrayError::into_message)?;
    extract_response(&responses, |response| match response {
        IpcResponse::Config { config } => Some(config.clone()),
        _ => None,
    })
    .map_err(TrayError::into_message)
}

#[tauri::command]
pub async fn save_config(app: AppHandle, config: AppConfig) -> Result<(), String> {
    let _lease = connection_lease(&app)?;
    let new_mode = config.connection_mode;
    // Best effort: a failed pre-read only skips the user-layer sync.
    let previous = previous_mode_and_connected().await;
    let responses = ipc_call(IpcCommand::SaveConfig { config })
        .await
        .map_err(TrayError::into_message)?;
    expect_ok(&responses).map_err(TrayError::into_message)?;

    if let Some((old_mode, connected)) = previous {
        match user_proxy_action_after_save(old_mode, new_mode, connected) {
            UserProxyAction::Enable => enable_current_user_proxy().await?,
            UserProxyAction::Restore => disable_current_user_proxy().await?,
            UserProxyAction::Nothing => {}
        }
    }
    Ok(())
}

/// Whether the tray-owned current-user proxy layer (Windows HKCU) belongs to `mode`.
fn wants_user_proxy_layer(mode: ConnectionMode) -> bool {
    mode == ConnectionMode::Proxy
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UserProxyAction {
    Enable,
    Restore,
    Nothing,
}

/// Decide the HKCU sync after a successful `SaveConfig`.
fn user_proxy_action_after_save(
    old: ConnectionMode,
    new: ConnectionMode,
    connected: bool,
) -> UserProxyAction {
    if old == new {
        return UserProxyAction::Nothing;
    }
    if !wants_user_proxy_layer(new) {
        // Restoring is idempotent, so it does not depend on `connected`.
        UserProxyAction::Restore
    } else if connected {
        UserProxyAction::Enable
    } else {
        UserProxyAction::Nothing
    }
}

/// Persisted mode before the save plus whether the engine is currently up.
#[cfg(target_os = "windows")]
async fn previous_mode_and_connected() -> Option<(ConnectionMode, bool)> {
    let old = get_config().await.ok()?.connection_mode;
    let responses = ipc_call(IpcCommand::GetStatus).await.ok()?;
    let connected = extract_response(&responses, |response| match response {
        IpcResponse::Status { snapshot } => Some(snapshot.engine.running),
        _ => None,
    })
    .ok()?;
    Some((old, connected))
}

#[cfg(not(target_os = "windows"))]
async fn previous_mode_and_connected() -> Option<(ConnectionMode, bool)> {
    None
}

#[tauri::command]
pub async fn get_rules() -> Result<RulesView, String> {
    let responses = ipc_call(IpcCommand::GetRules)
        .await
        .map_err(TrayError::into_message)?;
    let (whitelist, bypass) = extract_response(&responses, |response| match response {
        IpcResponse::Rules { whitelist, bypass } => Some((whitelist.clone(), bypass.clone())),
        _ => None,
    })
    .map_err(TrayError::into_message)?;
    Ok(RulesView { whitelist, bypass })
}

#[tauri::command]
pub async fn save_rules(
    whitelist: Vec<WhitelistEntry>,
    bypass: Vec<BypassEntry>,
) -> Result<(), String> {
    let responses = ipc_call(IpcCommand::SaveRules { whitelist, bypass })
        .await
        .map_err(TrayError::into_message)?;
    expect_ok(&responses).map_err(TrayError::into_message)
}

#[tauri::command]
pub async fn install_subscription(
    app: AppHandle,
    url: Option<String>,
    local_file: Option<String>,
) -> Result<SubscriptionResult, String> {
    let source = subscription_source_from_user_choice(url, local_file).await?;

    let (metadata, phases) =
        ipc_subscription_call(IpcCommand::InstallSubscription { source }, |progress| {
            let _ = app.emit("subscription-progress", &progress);
        })
        .await
        .map_err(TrayError::into_message)?;

    Ok(SubscriptionResult { metadata, phases })
}

#[tauri::command]
pub async fn update_subscription(app: AppHandle) -> Result<SubscriptionResult, String> {
    let (metadata, phases) = ipc_subscription_call(IpcCommand::UpdateSubscription, |progress| {
        let _ = app.emit("subscription-progress", &progress);
    })
    .await
    .map_err(TrayError::into_message)?;

    Ok(SubscriptionResult { metadata, phases })
}

#[tauri::command]
pub async fn delete_subscription() -> Result<(), String> {
    let responses = ipc_call(IpcCommand::DeleteSubscription)
        .await
        .map_err(TrayError::into_message)?;
    expect_ok(&responses).map_err(TrayError::into_message)
}

#[tauri::command]
pub async fn select_profile(tag: String) -> Result<SubscriptionMetadata, String> {
    let responses = ipc_call(IpcCommand::SelectProfile { tag })
        .await
        .map_err(TrayError::into_message)?;
    extract_response(&responses, |response| match response {
        IpcResponse::Subscription { metadata } => Some(metadata.clone()),
        _ => None,
    })
    .map_err(TrayError::into_message)
}

#[tauri::command]
pub fn compute_apply_summary(current: RulesView, proposed: RulesView) -> ApplySummary {
    crate::types::compute_apply_summary(&current, &proposed)
}

#[tauri::command]
pub async fn open_logs() -> Result<(), String> {
    let log_dir = default_log_dir();
    open::that(log_dir).map_err(|error| format!("Could not open logs folder: {error}"))
}

#[tauri::command]
pub async fn tail_logs(
    after_id: Option<u64>,
    limit: Option<u32>,
    sources: Option<Vec<proxy_core::LogSource>>,
    levels: Option<Vec<proxy_core::LogLevel>>,
) -> Result<proxy_core::LogTailResponse, String> {
    let responses = match ipc_call(IpcCommand::TailLogs {
        after_id,
        limit,
        sources: sources.clone(),
        levels: levels.clone(),
    })
    .await
    {
        Ok(responses) => responses,
        Err(error) if is_compat_transport_error(&error) => {
            return Ok(crate::commands::compat::tail_logs_from_disk(
                after_id, limit, sources, levels,
            ));
        }
        Err(error) => return Err(error.into_message()),
    };

    match extract_response(&responses, |response| match response {
        IpcResponse::LogTail {
            events,
            next_cursor,
        } => Some(proxy_core::LogTailResponse {
            events: events.clone(),
            next_cursor: *next_cursor,
        }),
        _ => None,
    }) {
        Ok(response) => Ok(response),
        Err(error) if is_compat_transport_error(&error) => Ok(
            crate::commands::compat::tail_logs_from_disk(after_id, limit, sources, levels),
        ),
        Err(error) => Err(error.into_message()),
    }
}

#[tauri::command]
pub async fn get_metrics() -> Result<RuntimeMetricsSnapshot, String> {
    let responses = match ipc_call(IpcCommand::GetMetrics).await {
        Ok(responses) => responses,
        Err(error) if is_compat_transport_error(&error) => {
            return fallback_metrics_snapshot()
                .await
                .map_err(TrayError::into_message);
        }
        Err(error) => return Err(error.into_message()),
    };

    let snapshot = match extract_response(&responses, |response| match response {
        IpcResponse::Metrics { snapshot } => Some(snapshot.clone()),
        _ => None,
    }) {
        Ok(snapshot) => snapshot,
        Err(error) if is_compat_transport_error(&error) => {
            return fallback_metrics_snapshot()
                .await
                .map_err(TrayError::into_message);
        }
        Err(error) => return Err(error.into_message()),
    };

    let no_live_data = snapshot.source == MetricsSource::Unavailable
        && snapshot.ping_ms.is_none()
        && snapshot.rx_bps.is_none()
        && snapshot.tx_bps.is_none();
    if no_live_data {
        if let Ok(fallback) = fallback_metrics_snapshot().await {
            return Ok(fallback);
        }
    }

    Ok(snapshot)
}

#[tauri::command]
pub async fn get_metrics_history() -> Result<Vec<RuntimeMetricsSnapshot>, String> {
    let responses = match ipc_call(IpcCommand::GetMetricsHistory).await {
        Ok(responses) => responses,
        Err(error) if is_compat_transport_error(&error) => {
            return match fallback_metrics_snapshot().await {
                Ok(snapshot) => Ok(vec![snapshot]),
                Err(_) => Ok(Vec::new()),
            };
        }
        Err(error) => return Err(error.into_message()),
    };

    match extract_response(&responses, |response| match response {
        IpcResponse::MetricsHistory { samples, .. } => Some(samples.clone()),
        _ => None,
    }) {
        Ok(samples) => Ok(samples),
        Err(error) if is_compat_transport_error(&error) => Ok(Vec::new()),
        Err(error) => Err(error.into_message()),
    }
}

#[tauri::command]
pub async fn get_transport_paths(
    app: AppHandle,
    allow_relay_fallback: Option<bool>,
) -> Result<TransportPathsSnapshot, String> {
    let allow = match allow_relay_fallback {
        Some(value) => Some(value),
        None => Some(
            crate::relay_preferences::get_allow_relay_fallback(app)
                .await
                .unwrap_or(false),
        ),
    };
    let responses = ipc_call(IpcCommand::GetTransportPaths {
        allow_relay_fallback: allow,
    })
    .await
    .map_err(TrayError::into_message)?;
    extract_response(&responses, |response| match response {
        IpcResponse::TransportPaths { snapshot } => Some(snapshot.clone()),
        _ => None,
    })
    .map_err(TrayError::into_message)
}

#[tauri::command]
pub async fn compare_transport_paths(
    app: AppHandle,
    allow_relay_fallback: Option<bool>,
) -> Result<TransportPathsSnapshot, String> {
    let allow = match allow_relay_fallback {
        Some(value) => Some(value),
        None => Some(
            crate::relay_preferences::get_allow_relay_fallback(app)
                .await
                .unwrap_or(false),
        ),
    };
    let responses = ipc_call(IpcCommand::CompareTransportPaths {
        allow_relay_fallback: allow,
    })
    .await
    .map_err(TrayError::into_message)?;
    extract_response(&responses, |response| match response {
        IpcResponse::TransportPaths { snapshot } => Some(snapshot.clone()),
        _ => None,
    })
    .map_err(TrayError::into_message)
}

#[tauri::command]
pub async fn get_macos_service_freshness() -> service::MacosServiceFreshnessView {
    let probe = match ipc_call(IpcCommand::GetStatus).await {
        Ok(responses) => {
            match extract_response(&responses, |response| match response {
                IpcResponse::Status { snapshot } => Some(snapshot.service.build.clone()),
                _ => None,
            }) {
                Ok(build) => service::ServiceProbe::Answered(build),
                Err(_) => service::ServiceProbe::Unreachable,
            }
        }
        Err(_) => service::ServiceProbe::Unreachable,
    };
    service::get_service_freshness(probe)
}

/// Build identity of this tray app (compared against `ServiceStatus.build`).
#[tauri::command]
pub fn get_app_build() -> proxy_core::BuildInfo {
    proxy_core::build_info!()
}

#[tauri::command]
pub fn get_macos_daemon_status() -> service::MacosDaemonRegistrationView {
    service::get_registration_status()
}

#[tauri::command]
pub async fn register_macos_daemon() -> Result<service::MacosDaemonRegistrationView, String> {
    service::register_daemon().await
}

#[tauri::command]
pub async fn install_unsigned_macos_daemon() -> Result<service::MacosDaemonRegistrationView, String>
{
    service::install_unsigned_daemon()
}

#[tauri::command]
pub async fn unregister_macos_daemon(app: AppHandle) -> Result<(), String> {
    let _lease = connection_lease(&app)?;
    // Disable proxy before unregistering the privileged daemon.
    disable_proxy_with_existing_lease().await.map_err(|error| {
        format!(
            "Could not disable proxy before unregistering the background service: {error}. \
             Disable proxy manually, then retry unregister."
        )
    })?;
    service::unregister_daemon()
}

#[tauri::command]
pub fn open_macos_login_items_settings() -> Result<(), String> {
    service::open_login_items_settings()
}

#[tauri::command]
pub fn open_windows_services() -> Result<(), String> {
    open_windows_services_impl()
}

#[tauri::command]
pub async fn preview_xray_config(
    transport_tuning: Option<proxy_core::TransportTuningConfig>,
) -> Result<XrayConfigPreviewView, String> {
    let responses = ipc_call(IpcCommand::PreviewXrayConfig { transport_tuning })
        .await
        .map_err(TrayError::into_message)?;
    extract_response(&responses, |response| match response {
        IpcResponse::XrayConfigPreview {
            config,
            capabilities,
            selected_profile_tag,
        } => Some(XrayConfigPreviewView {
            config: config.clone(),
            capabilities: capabilities.clone(),
            selected_profile_tag: selected_profile_tag.clone(),
        }),
        _ => None,
    })
    .map_err(TrayError::into_message)
}

#[cfg(desktop)]
#[tauri::command]
pub fn get_app_surface() -> String {
    "desktop".to_string()
}

#[cfg(target_os = "windows")]
fn current_user_adapter() -> Box<dyn proxy_os::model::adapter::SystemProxyAdapter> {
    proxy_os::create_current_user_adapter(Some(current_user_state_dir()))
}

#[cfg(target_os = "windows")]
async fn enable_current_user_proxy() -> Result<(), String> {
    // The effective mode is what the service reports now, not a config read that may
    // predate a mode switch.
    if !wants_user_proxy_layer(get_status().await?.snapshot.mode) {
        return disable_current_user_proxy().await;
    }
    let config = get_config().await?;
    let bypass = config
        .bypass
        .iter()
        .filter(|entry| entry.enabled)
        .map(|entry| entry.value.clone())
        .collect::<Vec<_>>();

    current_user_adapter()
        .enable("127.0.0.1", config.local_port, &bypass)
        .map_err(|error| format!("Failed to update current user proxy settings: {error}"))
}

#[cfg(not(target_os = "windows"))]
async fn enable_current_user_proxy() -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) async fn disable_current_user_proxy() -> Result<(), String> {
    current_user_adapter()
        .disable()
        .map_err(|error| format!("Failed to restore current user proxy settings: {error}"))
}

#[cfg(not(target_os = "windows"))]
pub(crate) async fn disable_current_user_proxy() -> Result<(), String> {
    Ok(())
}

/// Restores Windows HKCU proxy when the service is unreachable without touching foreign
/// proxies or unrelated loopback proxies: restores a validated saved snapshot only when
/// live HKCU still matches the exact endpoint Fracture applied. Runs all registry and
/// snapshot I/O on a blocking worker thread.
#[cfg(target_os = "windows")]
pub(crate) async fn disable_owned_current_user_proxy() -> Result<(), String> {
    tokio::task::spawn_blocking(disable_owned_current_user_proxy_blocking)
        .await
        .map_err(|error| format!("Offline proxy cleanup task failed: {error}"))?
}

#[cfg(any(target_os = "windows", test))]
fn load_offline_cleanup_plan(
    adapter: &dyn proxy_os::model::adapter::SystemProxyAdapter,
) -> Result<
    (
        proxy_os::model::adapter::OfflineProxyCleanupPlan,
        proxy_os::model::adapter::SavedSnapshotState,
    ),
    String,
> {
    use proxy_os::model::adapter::{
        plan_offline_user_proxy_cleanup, OfflineProxyCleanupPlan, SavedSnapshotState,
    };

    let saved_state = adapter
        .saved_snapshot_state()
        .map_err(|error| format!("Failed to inspect saved proxy snapshot: {error}"))?;
    if let SavedSnapshotState::Unreadable(reason) = &saved_state {
        return Err(format!("Saved proxy snapshot is unreadable: {reason}"));
    }
    let report = adapter
        .status()
        .map_err(|error| format!("Failed to read current user proxy settings: {error}"))?;
    let Some(layer) = report.user_proxy.as_ref() else {
        return Ok((OfflineProxyCleanupPlan::LeaveUntouched, saved_state));
    };
    let plan = plan_offline_user_proxy_cleanup(
        layer,
        &saved_state,
        proxy_core::consts::net::LOOPBACK_HOST,
        proxy_core::consts::net::DEFAULT_MIXED_PORT,
    );
    Ok((plan, saved_state))
}

#[cfg(target_os = "windows")]
fn disable_owned_current_user_proxy_blocking() -> Result<(), String> {
    use proxy_os::model::adapter::{OfflineProxyCleanupPlan, SavedSnapshotState};

    let adapter = current_user_adapter();
    let (plan, saved_state) = load_offline_cleanup_plan(adapter.as_ref())?;
    match plan {
        OfflineProxyCleanupPlan::LeaveUntouched => Ok(()),
        OfflineProxyCleanupPlan::RestoreSnapshot => {
            let SavedSnapshotState::Loaded(snapshot) = &saved_state else {
                return Ok(());
            };
            adapter
                .restore_and_forget(snapshot)
                .map_err(|error| format!("Failed to restore current user proxy settings: {error}"))
        }
        OfflineProxyCleanupPlan::ClearOwnedDefault => adapter
            .disable_owned(
                proxy_core::consts::net::LOOPBACK_HOST,
                proxy_core::consts::net::DEFAULT_MIXED_PORT,
            )
            .map_err(|error| {
                format!("Failed to clear orphaned current user proxy settings: {error}")
            }),
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) async fn disable_owned_current_user_proxy() -> Result<(), String> {
    Ok(())
}

#[cfg(any(target_os = "windows", test))]
async fn enrich_offline_user_proxy_status_with<F, Log>(
    snapshot: &mut proxy_core::StatusSnapshot,
    make_adapter: F,
    mut on_warn: Log,
) where
    F: FnOnce() -> Box<dyn proxy_os::model::adapter::SystemProxyAdapter> + Send + 'static,
    Log: FnMut(&str),
{
    let outcome = tokio::task::spawn_blocking(move || {
        let adapter = make_adapter();
        let (plan, _) = load_offline_cleanup_plan(adapter.as_ref())?;
        Ok::<bool, String>(!matches!(
            plan,
            proxy_os::model::adapter::OfflineProxyCleanupPlan::LeaveUntouched
        ))
    })
    .await
    .map_err(|error| format!("offline proxy inspection task failed: {error}"))
    .and_then(|result| result);

    match outcome {
        Ok(true) => {
            snapshot.proxy.user_proxy_enabled = true;
            snapshot.proxy.enabled = true;
        }
        Ok(false) => {}
        Err(error) => on_warn(&format!(
            "[fracture] offline HKCU proxy inspection failed: {error}"
        )),
    }
}

/// Enriches an offline status snapshot (when the service is unreachable) only if Fracture owns
/// the active Windows HKCU proxy, so stale-proxy recovery fires without touching foreign proxies.
#[cfg(target_os = "windows")]
pub(crate) async fn enrich_offline_user_proxy_status(snapshot: &mut proxy_core::StatusSnapshot) {
    enrich_offline_user_proxy_status_with(snapshot, current_user_adapter, |message| {
        log::warn!("{message}");
    })
    .await;
}

#[cfg(not(target_os = "windows"))]
pub(crate) async fn enrich_offline_user_proxy_status(_snapshot: &mut proxy_core::StatusSnapshot) {}

#[cfg(target_os = "windows")]
fn enrich_current_user_proxy_status(snapshot: &mut proxy_core::StatusSnapshot) {
    if let Ok(report) = current_user_adapter().status() {
        let user_enabled = report
            .user_proxy
            .as_ref()
            .map(|layer| layer.enabled)
            .unwrap_or(report.enabled);
        snapshot.proxy.user_proxy_enabled = user_enabled;
        snapshot.proxy.enabled = user_enabled || snapshot.proxy.winhttp_enabled;
    }
}

#[cfg(not(target_os = "windows"))]
fn enrich_current_user_proxy_status(_snapshot: &mut proxy_core::StatusSnapshot) {}

#[cfg(target_os = "windows")]
fn open_windows_services_impl() -> Result<(), String> {
    std::process::Command::new("cmd")
        .args(["/C", "start", "", "services.msc"])
        .spawn()
        .map_err(|error| format!("Could not open Windows Services: {error}"))?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn open_windows_services_impl() -> Result<(), String> {
    Err("Windows Services is only available on Windows.".to_string())
}

fn is_compat_transport_error(error: &TrayError) -> bool {
    matches!(
        error,
        TrayError::Ipc(inner)
            if matches!(inner.kind, IpcErrorKind::Io | IpcErrorKind::ServiceBusy)
    )
}

async fn subscription_source_from_user_choice(
    url: Option<String>,
    local_file: Option<String>,
) -> Result<SubscriptionSource, String> {
    match (url, local_file) {
        (Some(url), _) if !url.trim().is_empty() => Ok(SubscriptionSource::Url { url }),
        (_, Some(path)) if !path.trim().is_empty() => {
            let body = tokio::fs::read_to_string(path.trim())
                .await
                .map_err(|error| format!("Failed to read subscription file: {error}"))?;
            Ok(SubscriptionSource::Inline { body })
        }
        _ => Err("Provide a subscription URL or a local file path".to_string()),
    }
}

async fn fallback_metrics_snapshot() -> Result<RuntimeMetricsSnapshot, TrayError> {
    let responses = ipc_call(IpcCommand::GetStatus).await?;
    let status_snapshot = extract_response(&responses, |response| match response {
        IpcResponse::Status { snapshot } => Some(snapshot.clone()),
        _ => None,
    })?;

    if !status_snapshot.engine.listening {
        crate::commands::compat::reset_metrics_cache();
        return Ok(RuntimeMetricsSnapshot {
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
        });
    }

    crate::commands::compat::sample_metrics_from_xray(
        status_snapshot.engine.port,
        status_snapshot.mode,
        status_snapshot.engine.active_outbound.as_deref(),
    )
    .await
    .map_err(|message| TrayError::unexpected(IpcErrorKind::Internal, message))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_file_choice_reads_body_as_inline() {
        let dir = std::env::temp_dir();
        let path = dir.join(format!(
            "fracture-be01-sub-{}.txt",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("time")
                .as_nanos()
        ));
        std::fs::write(
            &path,
            "vless://uuid@example.com:443?type=tcp&security=none#be01",
        )
        .expect("write temp subscription");

        let source =
            subscription_source_from_user_choice(None, Some(path.to_string_lossy().into_owned()))
                .await
                .expect("read local file as inline");

        match source {
            SubscriptionSource::Inline { body } => {
                assert!(body.contains("vless://uuid@example.com"));
            }
            other => panic!("expected Inline, got {other:?}"),
        }

        let _ = std::fs::remove_file(path);
    }

    #[tokio::test]
    async fn url_choice_does_not_read_file() {
        let source = subscription_source_from_user_choice(
            Some("https://example.com/sub".to_string()),
            Some("/does/not/matter.txt".to_string()),
        )
        .await
        .expect("url wins");
        assert_eq!(
            source,
            SubscriptionSource::Url {
                url: "https://example.com/sub".to_string()
            }
        );
    }

    #[test]
    fn user_layer_only_in_proxy_mode() {
        assert!(wants_user_proxy_layer(ConnectionMode::Proxy));
        assert!(!wants_user_proxy_layer(ConnectionMode::Tunnel));
    }

    #[test]
    fn save_transition_decides_user_layer_action() {
        use ConnectionMode::{Proxy, Tunnel};
        use UserProxyAction::{Enable, Nothing, Restore};
        let cases = [
            (Proxy, Tunnel, true, Restore),
            (Proxy, Tunnel, false, Restore),
            (Tunnel, Proxy, true, Enable),
            (Tunnel, Proxy, false, Nothing),
            (Proxy, Proxy, true, Nothing),
            (Tunnel, Tunnel, true, Nothing),
            (Tunnel, Tunnel, false, Nothing),
        ];
        for (old, new, connected, want) in cases {
            assert_eq!(
                user_proxy_action_after_save(old, new, connected),
                want,
                "{old:?}->{new:?} connected={connected}"
            );
        }
    }

    #[tokio::test]
    async fn disable_proxy_still_restores_owned_user_proxy_when_service_ipc_fails() {
        let mut owned_restore_called = false;
        let ipc_error = TrayError::Ipc(proxy_core::ProxyError::with_kind(
            IpcErrorKind::Io,
            "io",
            "service unreachable",
        ));
        let result = finish_disable_proxy(
            Err(ipc_error),
            || async { panic!("must not blindly disable when IPC failed") },
            || async {
                owned_restore_called = true;
                Ok(())
            },
        )
        .await;

        assert!(owned_restore_called);
        assert_eq!(result, Err("service unreachable".to_string()));
    }

    #[tokio::test]
    async fn disable_proxy_does_not_run_offline_hkcu_cleanup_on_service_rejection() {
        let mut owned_restore_called = false;
        let service_error = TrayError::Service(proxy_core::ProxyError::with_kind(
            IpcErrorKind::Unauthorized,
            "unauthorized",
            "peer rejected",
        ));
        let result = finish_disable_proxy(
            Err(service_error),
            || async { panic!("must not disable when service rejected") },
            || async {
                owned_restore_called = true;
                Ok(())
            },
        )
        .await;

        assert!(!owned_restore_called);
        assert_eq!(result, Err("peer rejected".to_string()));
    }

    #[tokio::test]
    async fn disable_proxy_preserves_both_ipc_and_offline_cleanup_errors() {
        let ipc_error = TrayError::Ipc(proxy_core::ProxyError::with_kind(
            IpcErrorKind::Io,
            "io",
            "service unreachable",
        ));
        let result = finish_disable_proxy(
            Err(ipc_error),
            || async { panic!("must not call blind disable when IPC failed") },
            || async { Err("registry access denied".to_string()) },
        )
        .await;

        assert_eq!(
            result,
            Err(
                "service unreachable (offline user proxy cleanup also failed: registry access denied)"
                    .to_string()
            )
        );
    }

    #[tokio::test]
    async fn disable_proxy_does_not_run_offline_cleanup_on_permission_denied_ipc_error() {
        let mut owned_restore_called = false;
        let denied = TrayError::Ipc(proxy_core::ProxyError::with_kind(
            IpcErrorKind::Unauthorized,
            "unauthorized",
            "permission denied",
        ));
        let result = finish_disable_proxy(
            Err(denied),
            || async { panic!("must not call blind disable on permission denied") },
            || async {
                owned_restore_called = true;
                Ok(())
            },
        )
        .await;

        assert!(!owned_restore_called);
        assert_eq!(result, Err("permission denied".to_string()));
    }

    struct StubUserProxyAdapter {
        saved_state: proxy_os::model::adapter::SavedSnapshotState,
        status_result: Result<proxy_os::model::adapter::ProxyStatusReport, proxy_os::OsProxyError>,
    }

    impl proxy_os::model::adapter::SystemProxyAdapter for StubUserProxyAdapter {
        fn enable(
            &self,
            _host: &str,
            _port: u16,
            _bypass: &[String],
        ) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn disable(&self) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn status(
            &self,
        ) -> Result<proxy_os::model::adapter::ProxyStatusReport, proxy_os::OsProxyError> {
            self.status_result.clone()
        }

        fn snapshot(
            &self,
        ) -> Result<proxy_os::model::snapshot::ProxySnapshot, proxy_os::OsProxyError> {
            Err(proxy_os::OsProxyError::UnsupportedPlatform)
        }

        fn disable_owned(&self, _host: &str, _port: u16) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn restore(
            &self,
            _snapshot: &proxy_os::model::snapshot::ProxySnapshot,
        ) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn restore_and_forget(
            &self,
            _snapshot: &proxy_os::model::snapshot::ProxySnapshot,
        ) -> Result<(), proxy_os::OsProxyError> {
            Ok(())
        }

        fn saved_snapshot_state(
            &self,
        ) -> Result<proxy_os::model::adapter::SavedSnapshotState, proxy_os::OsProxyError> {
            Ok(self.saved_state.clone())
        }
    }

    fn user_proxy_report(host: &str, port: u16) -> proxy_os::model::adapter::ProxyStatusReport {
        let ep = proxy_os::model::adapter::ProxyEndpointStatus {
            enabled: true,
            host: Some(host.to_string()),
            port: Some(port),
        };
        let layer = proxy_os::model::adapter::ProxyLayerStatus {
            enabled: true,
            http: ep.clone(),
            https: ep.clone(),
            socks: ep.clone(),
        };
        proxy_os::model::adapter::ProxyStatusReport {
            enabled: true,
            http: ep.clone(),
            https: ep.clone(),
            socks: ep,
            managed_services: Vec::new(),
            user_proxy: Some(layer),
            winhttp_proxy: None,
        }
    }

    #[tokio::test]
    async fn offline_status_enrichment_sets_both_flags_for_owned_proxy_without_warning() {
        let mut snapshot = proxy_core::StatusSnapshot::default();
        let mut warnings = Vec::new();
        let report = user_proxy_report(
            proxy_core::consts::net::LOOPBACK_HOST,
            proxy_core::consts::net::DEFAULT_MIXED_PORT,
        );

        enrich_offline_user_proxy_status_with(
            &mut snapshot,
            move || {
                Box::new(StubUserProxyAdapter {
                    saved_state: proxy_os::model::adapter::SavedSnapshotState::Absent,
                    status_result: Ok(report),
                })
            },
            |message| warnings.push(message.to_string()),
        )
        .await;

        assert!(warnings.is_empty());
        assert!(snapshot.proxy.user_proxy_enabled);
        assert!(snapshot.proxy.enabled);
    }

    #[tokio::test]
    async fn offline_status_enrichment_leaves_flags_false_for_foreign_proxy_without_warning() {
        let mut snapshot = proxy_core::StatusSnapshot::default();
        let mut warnings = Vec::new();
        let report = user_proxy_report("10.0.0.5", 8080);

        enrich_offline_user_proxy_status_with(
            &mut snapshot,
            move || {
                Box::new(StubUserProxyAdapter {
                    saved_state: proxy_os::model::adapter::SavedSnapshotState::Absent,
                    status_result: Ok(report),
                })
            },
            |message| warnings.push(message.to_string()),
        )
        .await;

        assert!(warnings.is_empty());
        assert!(!snapshot.proxy.user_proxy_enabled);
        assert!(!snapshot.proxy.enabled);
    }

    #[tokio::test]
    async fn offline_status_enrichment_logs_warning_for_unreadable_snapshot() {
        let mut snapshot = proxy_core::StatusSnapshot::default();
        let mut warnings = Vec::new();
        let report = user_proxy_report(
            proxy_core::consts::net::LOOPBACK_HOST,
            proxy_core::consts::net::DEFAULT_MIXED_PORT,
        );

        enrich_offline_user_proxy_status_with(
            &mut snapshot,
            move || {
                Box::new(StubUserProxyAdapter {
                    saved_state: proxy_os::model::adapter::SavedSnapshotState::Unreadable(
                        "corrupt json".into(),
                    ),
                    status_result: Ok(report),
                })
            },
            |message| warnings.push(message.to_string()),
        )
        .await;

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("[fracture]"));
        assert!(warnings[0].contains("corrupt json"));
        assert!(!snapshot.proxy.user_proxy_enabled);
        assert!(!snapshot.proxy.enabled);
    }

    #[tokio::test]
    async fn offline_status_enrichment_logs_warning_on_status_read_failure() {
        let mut snapshot = proxy_core::StatusSnapshot::default();
        let mut warnings = Vec::new();

        enrich_offline_user_proxy_status_with(
            &mut snapshot,
            || {
                Box::new(StubUserProxyAdapter {
                    saved_state: proxy_os::model::adapter::SavedSnapshotState::Absent,
                    status_result: Err(proxy_os::OsProxyError::ReadFailed(
                        "registry access denied".into(),
                    )),
                })
            },
            |message| warnings.push(message.to_string()),
        )
        .await;

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("[fracture]"));
        assert!(warnings[0].contains("registry access denied"));
        assert!(!snapshot.proxy.user_proxy_enabled);
        assert!(!snapshot.proxy.enabled);
    }

    #[tokio::test]
    async fn offline_status_enrichment_logs_warning_when_worker_panics() {
        let mut snapshot = proxy_core::StatusSnapshot::default();
        let mut warnings = Vec::new();

        enrich_offline_user_proxy_status_with(
            &mut snapshot,
            || -> Box<dyn proxy_os::model::adapter::SystemProxyAdapter> {
                panic!("simulated worker panic")
            },
            |message| warnings.push(message.to_string()),
        )
        .await;

        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("[fracture]"));
        assert!(warnings[0].contains("offline proxy inspection task failed"));
        assert!(!snapshot.proxy.user_proxy_enabled);
        assert!(!snapshot.proxy.enabled);
    }
}
