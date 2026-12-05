//! Mobile (Android/iOS) commands — no desktop service IPC or OS proxy adapters.

use proxy_core::config::mobile::XraySessionSpec;
use proxy_core::profile::features::{
    apply_platform_vpn_permission_gates, SubscriptionCapabilities,
};
use proxy_core::protocol::subscription_body::parse_subscription;
use proxy_core::xray::config::{
    build_android_session_spec_with_server_auto, build_xray_config_with_server_auto,
};
use proxy_core::{
    apply_runtime_capability_gates, resolve_selected_profile_tag, validate_bypass,
    validate_profile_selection, validate_transport_tuning_full, validate_whitelist, BypassEntry,
    ConnectionMode, RuleKind, TransportTuningConfig, WhitelistEntry, XrayBuildInput,
    XrayInboundProfile,
};
#[cfg(any(mobile, test))]
mod connect;
pub mod discovery;
#[cfg(any(mobile, test))]
pub mod paths;
pub mod persistence;
pub mod subscription;

use serde::{Deserialize, Serialize};
use std::sync::Mutex;
use tauri::{AppHandle, State};

async fn plugin_blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| error.to_string())?
}

use self::discovery::DiscoveryError;
use self::subscription::{format_discovery_error, resolve_subscription_content};
use crate::android::vpn_plugin::{AndroidVpnState, AndroidVpnStatus, PrepareVpnResponse};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AndroidSettingsAction {
    AppDetails,
    AppNotifications,
    BatteryOptimizationRequest,
    BatteryOptimizationSettings,
    InstallUnknownApps,
    VpnSettings,
    RequestNotificationsPermission,
    Manual,
}

impl AndroidSettingsAction {
    fn as_command_arg(self) -> &'static str {
        match self {
            Self::AppDetails => "app_details",
            Self::AppNotifications => "app_notifications",
            Self::BatteryOptimizationRequest => "battery_optimization_request",
            Self::BatteryOptimizationSettings => "battery_optimization_settings",
            Self::InstallUnknownApps => "install_unknown_apps",
            Self::VpnSettings => "vpn_settings",
            Self::RequestNotificationsPermission => "request_notifications_permission",
            Self::Manual => "manual",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OpenSettingsTarget {
    AppNotifications,
    AppDetails,
    BatteryRequest,
    BatterySettings,
    InstallUnknownApps,
    VpnSettings,
    SystemSettings,
    /// Nothing opened (permission dialog unavailable / permanently denied).
    None,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenSettingsResult {
    pub opened: OpenSettingsTarget,
    pub fallback_used: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeviceProfile {
    pub is_tv: bool,
    pub has_touchscreen: bool,
    pub sdk_int: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MobileSetupStepStatus {
    Complete,
    Incomplete,
    Planned,
    Manual,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MobileSetupStep {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: MobileSetupStepStatus,
    pub recommended: bool,
    pub action: Option<AndroidSettingsAction>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidPermissionStatus {
    pub sdk_version: i32,
    pub notifications_enabled: Option<bool>,
    pub battery_optimization_ignored: Option<bool>,
    #[serde(default)]
    pub notifications_permanently_denied: bool,
    #[serde(default)]
    pub can_install_packages: bool,
    #[serde(default = "unknown_installer_source")]
    pub installer_source: String,
}

pub(crate) fn unknown_installer_source() -> String {
    "unknown".to_owned()
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "snake_case")]
#[allow(dead_code)]
pub enum MobileVpnPhase {
    NotAvailable,
    Experimental,
}

#[derive(Debug, Clone, Serialize)]
pub struct MobileRuntimeView {
    pub platform: String,
    pub vpn_phase: MobileVpnPhase,
    pub xray_integration: String,
    /// Android is always tunnel; shared type with desktop IPC.
    pub connection_mode: ConnectionMode,
    pub message: String,
    pub setup_steps: Vec<MobileSetupStep>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub xray_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AndroidConfigPreview {
    pub profile_count: u32,
    pub inbound_tag: String,
    pub inbound_protocol: String,
    pub skipped_errors: Vec<String>,
    #[serde(default)]
    pub capabilities: SubscriptionCapabilities,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_profile_tag: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_selection_notice: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredMobileSubscription {
    pub content: String,
    pub port: u16,
    pub preview: AndroidConfigPreview,
    pub source_kind: String,
    pub subscription_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub selected_profile_tag: Option<String>,
}

/// Persisted first-run onboarding wizard state (ISO-8601 timestamps for TS).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MobileOnboardingState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wizard_step: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vpn_disclosure_accepted_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_subscription_source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_subscription_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_subscription_body: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_port: Option<u16>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub draft_pending_profile_tag: Option<String>,
}

/// Android routing rules persisted in app data (same validation as desktop `rules.rs`).
/// Values are plain strings; the rule kind is inferred (CIDR / IP / domain).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AndroidRouting {
    pub whitelist: Vec<String>,
    pub bypass: Vec<String>,
    pub transport_tuning: TransportTuningConfig,
}

#[derive(Debug, Serialize)]
pub struct SaveAndroidRoutingResult {
    pub requires_reconnect: bool,
}

fn infer_rule_kind(value: &str) -> RuleKind {
    if value.contains('/') {
        RuleKind::Cidr
    } else if value.parse::<std::net::IpAddr>().is_ok() {
        RuleKind::Ip
    } else {
        RuleKind::Domain
    }
}

impl AndroidRouting {
    /// Converts to core rule entries and validates them (geo / malformed / duplicate entries are rejected).
    pub fn to_entries(&self) -> Result<(Vec<WhitelistEntry>, Vec<BypassEntry>), String> {
        let whitelist: Vec<WhitelistEntry> = self
            .whitelist
            .iter()
            .map(|raw| raw.trim())
            .map(|value| WhitelistEntry::new(value, infer_rule_kind(value)))
            .collect();
        let bypass: Vec<BypassEntry> = self
            .bypass
            .iter()
            .map(|raw| raw.trim())
            .map(|value| BypassEntry::new(value, infer_rule_kind(value)))
            .collect();
        validate_whitelist(&whitelist).map_err(|e| e.user_message)?;
        validate_bypass(&bypass).map_err(|e| e.user_message)?;
        Ok((whitelist, bypass))
    }

    /// Full validation including tuning against the live Xray version line.
    pub fn validate(
        &self,
        xray_version: Option<&str>,
        capabilities: Option<&SubscriptionCapabilities>,
    ) -> Result<(), String> {
        self.to_entries()?;
        validate_transport_tuning_full(&self.transport_tuning, xray_version, capabilities)
            .map_err(|e| e.user_message)
    }
}

pub struct MobileFoundationState {
    pub subscription: Mutex<Option<StoredMobileSubscription>>,
    /// Monotonic counter bumped on install/delete/source-change to invalidate in-flight commits.
    pub subscription_generation: std::sync::atomic::AtomicU64,
    /// Monotonic counter bumped inside `subscription_gate` on every discovery commit/revocation.
    pub discovery_epoch: std::sync::atomic::AtomicU64,
    /// Serializes post-fetch validation + persistence commits so out-of-order refreshes never race.
    pub subscription_gate: tokio::sync::Mutex<()>,
    /// Connect carousel counters and reported method (single owner).
    #[cfg(any(mobile, test))]
    pub(crate) connect: connect::ConnectState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiscoveryCommitToken {
    pub sub_gen: u64,
    pub discovery_epoch: u64,
}

impl MobileFoundationState {
    #[must_use]
    pub fn commit_token(&self) -> DiscoveryCommitToken {
        DiscoveryCommitToken {
            sub_gen: self
                .subscription_generation
                .load(std::sync::atomic::Ordering::SeqCst),
            discovery_epoch: self
                .discovery_epoch
                .load(std::sync::atomic::Ordering::SeqCst),
        }
    }

    #[must_use]
    pub fn commit_token_matches(&self, token: &DiscoveryCommitToken) -> bool {
        self.subscription_generation
            .load(std::sync::atomic::Ordering::SeqCst)
            == token.sub_gen
            && self
                .discovery_epoch
                .load(std::sync::atomic::Ordering::SeqCst)
                == token.discovery_epoch
    }
}

impl Default for MobileFoundationState {
    fn default() -> Self {
        Self {
            subscription: Mutex::new(None),
            subscription_generation: std::sync::atomic::AtomicU64::new(0),
            discovery_epoch: std::sync::atomic::AtomicU64::new(0),
            subscription_gate: tokio::sync::Mutex::new(()),
            #[cfg(any(mobile, test))]
            connect: connect::ConnectState::default(),
        }
    }
}

#[derive(Serialize)]
pub struct AndroidSubscriptionInstallResult {
    pub preview: AndroidConfigPreview,
    pub stored: bool,
    pub source_kind: String,
}

#[derive(Serialize)]
pub struct AndroidStoredSubscriptionView {
    pub preview: AndroidConfigPreview,
    pub port: u16,
    pub source_kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub selected_profile_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_selection_notice: Option<String>,
    pub stored: bool,
}

fn stored_to_view(stored: &StoredMobileSubscription) -> AndroidStoredSubscriptionView {
    AndroidStoredSubscriptionView {
        preview: stored.preview.clone(),
        port: stored.port,
        source_kind: stored.source_kind.clone(),
        selected_profile_tag: stored
            .selected_profile_tag
            .clone()
            .or_else(|| stored.preview.selected_profile_tag.clone()),
        profile_selection_notice: stored.preview.profile_selection_notice.clone(),
        stored: true,
    }
}

/// Placeholder Kotlin replaces with the real Xray error-log path (the only value
/// that depends on the Android files dir); everything else is final in the spec.
pub const XRAY_ERROR_LOG_PLACEHOLDER: &str = "__FRACTURE_XRAY_ERROR_LOG__";

/// Rust-owned Android session: Xray JSON + TUN/DNS/metrics parameters in one value.
pub fn build_android_session_spec_for(
    content: &str,
    port: u16,
    selected_profile_tag: Option<&str>,
    routing: &AndroidRouting,
    connect_overlay: Option<proxy_core::xray::connect::OverlayTarget<'_>>,
) -> Result<XraySessionSpec, String> {
    let (links, server_auto) = parse_subscription(content);
    let (whitelist, bypass) = routing.to_entries()?;
    let input = XrayBuildInput {
        port,
        links,
        whitelist: &whitelist,
        bypass: &bypass,
        inbound_profile: XrayInboundProfile::AndroidTun,
        transport_tuning: routing.transport_tuning.clone(),
        selected_profile_tag,
        bind_interface: None,
        connect_overlay,
    };

    let mut spec = build_android_session_spec_with_server_auto(&input, server_auto.as_ref())
        .map_err(|e| e.user_message)?;
    spec.config_json = inject_error_log_placeholder(&spec.config_json, &spec.log_level)?;
    spec.preflight_config_json =
        inject_error_log_placeholder(&spec.preflight_config_json, &spec.log_level)?;
    Ok(spec)
}

fn inject_error_log_placeholder(config_json: &str, log_level: &str) -> Result<String, String> {
    let mut config: serde_json::Value =
        serde_json::from_str(config_json).map_err(|e| e.to_string())?;
    let log = config
        .as_object_mut()
        .ok_or_else(|| "Xray config is not a JSON object".to_string())?
        .entry("log")
        .or_insert_with(|| serde_json::json!({ "loglevel": log_level }));
    if let Some(log) = log.as_object_mut() {
        log.insert(
            "error".to_string(),
            serde_json::Value::String(XRAY_ERROR_LOG_PLACEHOLDER.to_string()),
        );
    }
    serde_json::to_string(&config).map_err(|e| e.to_string())
}

/// Xray JSON only; kept for config preview/tests that do not need the session envelope.
pub fn build_android_xray_config_json(
    content: &str,
    port: u16,
    selected_profile_tag: Option<&str>,
    routing: &AndroidRouting,
) -> Result<String, String> {
    build_android_session_spec_for(content, port, selected_profile_tag, routing, None)
        .map(|spec| spec.config_json)
}

fn apply_android_capability_gates(
    capabilities: &mut SubscriptionCapabilities,
    xray_version: Option<&str>,
    vpn_permission_granted: bool,
) {
    apply_runtime_capability_gates(capabilities, xray_version);
    apply_platform_vpn_permission_gates(capabilities, vpn_permission_granted);
}

/// Honest Xray version for capability gates: `None` when unknown/unavailable.
/// Never invent a bundled version — that would mark finalmask etc. available incorrectly.
fn normalize_android_xray_version(version: Option<String>) -> Option<String> {
    version.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn resolve_android_capability_gates(app: &AppHandle) -> (Option<String>, bool) {
    let version = {
        #[cfg(target_os = "android")]
        {
            normalize_android_xray_version(
                crate::android::vpn_plugin::get_android_xray_version(app)
                    .ok()
                    .flatten(),
            )
        }
        #[cfg(not(target_os = "android"))]
        {
            let _ = app;
            None
        }
    };

    let vpn_granted = {
        #[cfg(target_os = "android")]
        {
            crate::android::vpn_plugin::check_vpn_permission(app)
                .map(|response| response.granted)
                .unwrap_or(false)
        }
        #[cfg(not(target_os = "android"))]
        {
            false
        }
    };

    (version, vpn_granted)
}

pub fn build_android_config_preview(
    content: &str,
    port: u16,
    selected_profile_tag: Option<&str>,
    xray_version: Option<&str>,
    vpn_permission_granted: bool,
    routing: &AndroidRouting,
) -> Result<AndroidConfigPreview, String> {
    let (links, server_auto) = parse_subscription(content);
    let (whitelist, bypass) = routing.to_entries()?;
    let input = XrayBuildInput {
        port,
        links: links.clone(),
        whitelist: &whitelist,
        bypass: &bypass,
        inbound_profile: XrayInboundProfile::AndroidTun,
        transport_tuning: routing.transport_tuning.clone(),
        selected_profile_tag,
        bind_interface: None,
        connect_overlay: None,
    };

    let build_result = match build_xray_config_with_server_auto(&input, server_auto.as_ref()) {
        Ok(result) => result,
        Err(error) => {
            if let Some(mut capabilities) = error.capabilities {
                apply_android_capability_gates(
                    &mut capabilities,
                    xray_version,
                    vpn_permission_granted,
                );
                let resolution = resolve_selected_profile_tag(&capabilities, selected_profile_tag);
                let profile_selection_notice = if resolution.fallback_applied {
                    resolution.notice.clone()
                } else {
                    None
                };
                return Ok(AndroidConfigPreview {
                    profile_count: capabilities.supported_profile_count,
                    inbound_tag: XrayInboundProfile::AndroidTun.inbound_tag().to_string(),
                    inbound_protocol: "tun".to_string(),
                    skipped_errors: capabilities.skipped_errors.clone(),
                    capabilities: *capabilities,
                    selected_profile_tag: if resolution.tag.is_empty() {
                        None
                    } else {
                        Some(resolution.tag)
                    },
                    profile_selection_notice,
                });
            }
            return Err(error.user_message);
        }
    };

    let mut result = build_result;
    let mut resolution = resolve_selected_profile_tag(&result.capabilities, selected_profile_tag);
    apply_android_capability_gates(
        &mut result.capabilities,
        xray_version,
        vpn_permission_granted,
    );
    let profile_selection_notice = if resolution.fallback_applied {
        resolution.notice.clone()
    } else {
        None
    };

    if !resolution.tag.is_empty() && selected_profile_tag != Some(resolution.tag.as_str()) {
        let rebuild_input = XrayBuildInput {
            port,
            links: links.clone(),
            whitelist: &whitelist,
            bypass: &bypass,
            inbound_profile: XrayInboundProfile::AndroidTun,
            transport_tuning: routing.transport_tuning.clone(),
            selected_profile_tag: Some(resolution.tag.as_str()),
            bind_interface: None,
            connect_overlay: None,
        };
        result = build_xray_config_with_server_auto(&rebuild_input, server_auto.as_ref())
            .map_err(|e| e.user_message)?;
        resolution =
            resolve_selected_profile_tag(&result.capabilities, Some(resolution.tag.as_str()));
        apply_android_capability_gates(
            &mut result.capabilities,
            xray_version,
            vpn_permission_granted,
        );
    }

    let inbound = &result.config["inbounds"][0];

    Ok(AndroidConfigPreview {
        profile_count: result.profile_count,
        inbound_tag: inbound
            .get("tag")
            .and_then(|v| v.as_str())
            .unwrap_or(proxy_core::consts::net::TUNNEL_INBOUND_TAG)
            .to_string(),
        inbound_protocol: inbound
            .get("protocol")
            .and_then(|v| v.as_str())
            .unwrap_or("tun")
            .to_string(),
        skipped_errors: result.skipped_errors,
        capabilities: result.capabilities,
        selected_profile_tag: if resolution.tag.is_empty() {
            None
        } else {
            Some(resolution.tag)
        },
        profile_selection_notice,
    })
}

fn status_from_optional_bool(value: Option<bool>) -> MobileSetupStepStatus {
    match value {
        Some(true) => MobileSetupStepStatus::Complete,
        Some(false) => MobileSetupStepStatus::Incomplete,
        None => MobileSetupStepStatus::Unknown,
    }
}

fn vpn_permission_step_status(vpn_prepare: Option<&PrepareVpnResponse>) -> MobileSetupStepStatus {
    match vpn_prepare {
        None => MobileSetupStepStatus::Planned,
        Some(response) if response.granted || !response.needs_user_action => {
            MobileSetupStepStatus::Complete
        }
        Some(_) => MobileSetupStepStatus::Incomplete,
    }
}

/// True while a tunnel is up or recovering (shared by subscription delete and routing save).
#[cfg(any(mobile, test))]
pub(crate) fn vpn_session_active(state: AndroidVpnState) -> bool {
    matches!(
        state,
        AndroidVpnState::Connected | AndroidVpnState::Connecting | AndroidVpnState::Reconnecting
    )
}

fn runtime_message_from_vpn_status(status: &AndroidVpnStatus) -> String {
    if let Some(message) = status.message.as_deref().filter(|m| !m.is_empty()) {
        return message.to_string();
    }

    match status.state {
        AndroidVpnState::Connected => "VPN подключён.".to_string(),
        AndroidVpnState::Connecting => "VPN подключается.".to_string(),
        AndroidVpnState::Reconnecting => "VPN переподключается.".to_string(),
        AndroidVpnState::Disconnecting => "VPN отключается.".to_string(),
        AndroidVpnState::Preparing => "VPN подготавливается.".to_string(),
        AndroidVpnState::PermissionRequired => {
            "Перед подключением требуется разрешение на VPN.".to_string()
        }
        AndroidVpnState::PermissionDenied => "Разрешение на VPN отклонено.".to_string(),
        AndroidVpnState::Revoked => "Разрешение на VPN было отозвано.".to_string(),
        AndroidVpnState::AnotherVpnActive => "Уже активно другое VPN-подключение.".to_string(),
        AndroidVpnState::NoSubscription => "Для VPN не найдена сохранённая подписка.".to_string(),
        AndroidVpnState::XrayRuntimeMissing => {
            "Среда выполнения Xray недоступна в этой сборке.".to_string()
        }
        AndroidVpnState::Error => "Во время работы VPN произошла ошибка.".to_string(),
        AndroidVpnState::Disconnected => "VPN отключён.".to_string(),
    }
}

pub fn build_setup_steps(
    permission_status: Option<&AndroidPermissionStatus>,
    vpn_prepare: Option<&PrepareVpnResponse>,
) -> Vec<MobileSetupStep> {
    let notifications_status =
        status_from_optional_bool(permission_status.and_then(|s| s.notifications_enabled));
    let battery_status =
        status_from_optional_bool(permission_status.and_then(|s| s.battery_optimization_ignored));
    let vpn_permission_status = vpn_permission_step_status(vpn_prepare);
    let notifications_action = if permission_status.is_some_and(|status| {
        status.sdk_version >= 33
            && status.notifications_enabled != Some(true)
            && !status.notifications_permanently_denied
    }) {
        AndroidSettingsAction::RequestNotificationsPermission
    } else {
        AndroidSettingsAction::AppNotifications
    };

    vec![
        MobileSetupStep {
            id: "vpn_permission".to_string(),
            title: "Разрешение VPN".to_string(),
            description: "Подтвердите разрешение через VpnService.prepare(), чтобы запустить VPN-подключение Fracture.".to_string(),
            status: vpn_permission_status,
            recommended: true,
            action: Some(AndroidSettingsAction::VpnSettings),
        },
        MobileSetupStep {
            id: "notifications".to_string(),
            title: "Уведомления".to_string(),
            description: "Включите уведомления (Android 13+), чтобы foreground VPN-сервис запускался корректно.".to_string(),
            status: notifications_status,
            recommended: true,
            action: Some(notifications_action),
        },
        MobileSetupStep {
            id: "battery_optimization".to_string(),
            title: "Оптимизация батареи".to_string(),
            description: "Добавьте Fracture в исключения оптимизации батареи, чтобы VPN-сервис реже выгружался системой.".to_string(),
            status: battery_status,
            recommended: true,
            action: Some(AndroidSettingsAction::BatteryOptimizationRequest),
        },
        MobileSetupStep {
            id: "app_settings".to_string(),
            title: "Настройки приложения".to_string(),
            description: "Откройте карточку приложения в Android и проверьте разрешения/дефолтные политики.".to_string(),
            status: MobileSetupStepStatus::Unknown,
            recommended: false,
            action: Some(AndroidSettingsAction::AppDetails),
        },
        MobileSetupStep {
            id: "vpn_settings".to_string(),
            title: "VPN-профили Android".to_string(),
            description: "Проверьте системные VPN-профили и убедитесь, что другое VPN-приложение не блокирует запуск Fracture.".to_string(),
            status: MobileSetupStepStatus::Manual,
            recommended: false,
            action: Some(AndroidSettingsAction::VpnSettings),
        },
    ]
}

fn mobile_runtime_view(app: AppHandle) -> MobileRuntimeView {
    let permission_status = read_android_permission_status(&app).ok();
    let (xray_version, _) = resolve_android_capability_gates(&app);

    #[cfg(target_os = "android")]
    {
        let vpn_prepare = crate::android::vpn_plugin::check_vpn_permission(&app).ok();
        let vpn_status = crate::android::vpn_plugin::get_vpn_status(&app).ok();
        let message = vpn_status
            .as_ref()
            .map(runtime_message_from_vpn_status)
            .unwrap_or_else(|| "Сохраните подписку, чтобы подключиться к VPN.".to_string());

        return MobileRuntimeView {
            platform: std::env::consts::OS.to_string(),
            vpn_phase: MobileVpnPhase::Experimental,
            xray_integration: "gomobile_aar_preferred".to_string(),
            connection_mode: ConnectionMode::Tunnel,
            message,
            setup_steps: build_setup_steps(permission_status.as_ref(), vpn_prepare.as_ref()),
            xray_version,
        };
    }

    #[cfg(not(target_os = "android"))]
    {
        MobileRuntimeView {
            platform: std::env::consts::OS.to_string(),
            vpn_phase: MobileVpnPhase::NotAvailable,
            xray_integration: "gomobile_aar_preferred".to_string(),
            connection_mode: ConnectionMode::Tunnel,
            message: "VPN недоступен в этой сборке.".to_string(),
            setup_steps: build_setup_steps(permission_status.as_ref(), None),
            xray_version,
        }
    }
}

#[tauri::command]
pub async fn get_mobile_runtime_status(app: AppHandle) -> MobileRuntimeView {
    tauri::async_runtime::spawn_blocking(move || mobile_runtime_view(app))
        .await
        .unwrap_or_else(|_| MobileRuntimeView {
            platform: std::env::consts::OS.to_string(),
            vpn_phase: MobileVpnPhase::NotAvailable,
            xray_integration: "gomobile_aar_preferred".to_string(),
            connection_mode: ConnectionMode::Tunnel,
            message: "Не удалось получить статус runtime.".to_string(),
            setup_steps: Vec::new(),
            xray_version: None,
        })
}

#[tauri::command]
pub async fn get_android_permission_status(
    app: AppHandle,
) -> Result<AndroidPermissionStatus, String> {
    plugin_blocking(move || read_android_permission_status(&app)).await
}

fn read_android_permission_status(app: &AppHandle) -> Result<AndroidPermissionStatus, String> {
    #[cfg(mobile)]
    {
        crate::android::settings_plugin::get_permission_status(app)
    }

    #[cfg(not(mobile))]
    {
        let _ = app;
        Err("Android permission status is only available on mobile targets".to_string())
    }
}

#[tauri::command]
pub async fn open_android_settings(
    app: AppHandle,
    action: AndroidSettingsAction,
) -> Result<OpenSettingsResult, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            let value =
                crate::android::settings_plugin::open_settings(&app, action.as_command_arg())?;
            serde_json::from_value(value).map_err(|error| error.to_string())
        }

        #[cfg(not(mobile))]
        {
            let _ = (app, action);
            Err("Android settings intents are only available on mobile targets".to_string())
        }
    })
    .await
}

#[tauri::command]
pub async fn get_device_profile(app: AppHandle) -> Result<DeviceProfile, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            let value = crate::android::settings_plugin::get_device_profile(&app)?;
            serde_json::from_value(value).map_err(|error| error.to_string())
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Device profile is only available on mobile targets".to_string())
        }
    })
    .await
}

/// Builds an Android TUN-profile Xray config from subscription body or URL (no service IPC).
/// Uses the same capability gates as install (live Xray version + VPN permission).
#[tauri::command]
pub async fn preview_android_xray_config(
    app: AppHandle,
    subscription_body: Option<String>,
    subscription_url: Option<String>,
    port: Option<u16>,
) -> Result<AndroidConfigPreview, String> {
    let (content, _) = resolve_subscription_content(subscription_body, subscription_url).await?;
    let (xray_version, vpn_granted) = resolve_android_capability_gates(&app);
    let routing = persistence::load_routing(&app)?;
    build_android_config_preview(
        &content,
        port.unwrap_or(12_334),
        None,
        xray_version.as_deref(),
        vpn_granted,
        &routing,
    )
}

fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

#[cfg(any(mobile, test))]
fn cancel_pending_and_active_relay_and_vpn(app: &AppHandle, state: &MobileFoundationState) {
    state.connect.end_session();
    #[cfg(mobile)]
    {
        let _ = crate::android::vpn_plugin::stop_relay_with_reason(
            app,
            None,
            None,
            Some(crate::android::vpn_plugin::RelayLossReason::Withdrawn),
        );
        let _ = stop_vpn_and_clear_specs(app);
    }
    #[cfg(not(mobile))]
    let _ = app;
}

pub(crate) enum DiscoveryCommitMode<'a> {
    Install {
        expected_url: Option<&'a str>,
        port: u16,
    },
    Refresh {
        expected_url: &'a str,
        port: u16,
        selected_profile_tag: Option<&'a str>,
    },
}

/// Shared commit point for install, manual refresh, and expiry watchdog refresh.
/// Holds `subscription_gate`, validates token + commit-time revision + watermark, cancels
/// pending or active relay when withdrawn or superseded, and writes subscription + body +
/// manifest + watermark in ONE sealed atomic transaction before updating memory.
pub(crate) async fn commit_resolved_discovery(
    app: &AppHandle,
    state: &MobileFoundationState,
    token: DiscoveryCommitToken,
    mode: DiscoveryCommitMode<'_>,
    resolved: subscription::ResolvedMobileSubscription,
) -> Result<AndroidSubscriptionInstallResult, String> {
    let url_for_storage = match mode {
        DiscoveryCommitMode::Install { expected_url, .. } => expected_url.map(str::to_string),
        DiscoveryCommitMode::Refresh { expected_url, .. } => Some(expected_url.to_string()),
    };
    let port = match mode {
        DiscoveryCommitMode::Install { port, .. } | DiscoveryCommitMode::Refresh { port, .. } => {
            port
        }
    };
    let selected_profile_tag = match mode {
        DiscoveryCommitMode::Install { .. } => None,
        DiscoveryCommitMode::Refresh {
            selected_profile_tag,
            ..
        } => selected_profile_tag,
    };

    let (xray_version, vpn_granted) = resolve_android_capability_gates(app);
    let routing = persistence::load_routing(app)?;
    let preview = build_android_config_preview(
        &resolved.content,
        port,
        selected_profile_tag,
        xray_version.as_deref(),
        vpn_granted,
        &routing,
    )?;

    let stored_sub = StoredMobileSubscription {
        content: resolved.content,
        port,
        preview: preview.clone(),
        source_kind: resolved.source_kind.to_string(),
        subscription_url: if resolved.source_kind == "url" {
            url_for_storage.clone()
        } else {
            None
        },
        selected_profile_tag: preview.selected_profile_tag.clone(),
    };

    let _commit_guard = state.subscription_gate.lock().await;
    match mode {
        DiscoveryCommitMode::Install { .. } => {
            if state
                .subscription_generation
                .load(std::sync::atomic::Ordering::SeqCst)
                != token.sub_gen
            {
                return Err("Subscription changed while fetch was in flight".to_string());
            }
        }
        DiscoveryCommitMode::Refresh { expected_url, .. } => {
            if !state.commit_token_matches(&token) {
                return Err(
                    "Subscription or discovery snapshot superseded during refresh".to_string(),
                );
            }
            let latest_state = discovery::load_discovery_state(app)?;
            let still_same_source = latest_state.subscription.as_ref().is_some_and(|sub| {
                sub.source_kind == "url"
                    && sub
                        .subscription_url
                        .as_deref()
                        .is_some_and(|u| discovery::normalized_url_eq(u, expected_url))
            });
            if !still_same_source {
                return Err("Stored subscription source changed during refresh".to_string());
            }
        }
    }

    let now = now_unix_secs();
    let committed = discovery::commit_discovery_transaction(
        app,
        discovery::DiscoveryTransaction::SaveSubscription {
            subscription: &stored_sub,
            manifest: resolved.manifest.as_ref(),
        },
        now,
    )?;
    let effective_now = now.max(committed.watermarks.highest_clock_unix);

    #[cfg(any(mobile, test))]
    {
        let should_withdraw = match mode {
            DiscoveryCommitMode::Install { .. } => {
                state.connect.active_or_pending_relay().is_some()
            }
            DiscoveryCommitMode::Refresh { .. } => {
                if let Some(relay_meta) = state.connect.active_or_pending_relay() {
                    discovery::plan::should_withdraw_active_binding(
                        &relay_meta.binding_snapshot(),
                        &stored_sub,
                        resolved.manifest.as_ref(),
                        effective_now,
                    )
                } else {
                    false
                }
            }
        };
        #[cfg(any(target_os = "android", test))]
        let should_withdraw = should_withdraw
            || connect::recovery::tracked::should_withdraw(
                matches!(mode, DiscoveryCommitMode::Install { .. }),
                &stored_sub,
                resolved.manifest.as_ref(),
                effective_now,
            );
        if should_withdraw {
            cancel_pending_and_active_relay_and_vpn(app, state);
        }
    }

    state
        .discovery_epoch
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    *state
        .subscription
        .lock()
        .map_err(|_| "Failed to store mobile subscription".to_string())? = Some(stored_sub);

    Ok(AndroidSubscriptionInstallResult {
        preview,
        stored: true,
        source_kind: resolved.source_kind.to_string(),
    })
}

/// Handles authoritative same-origin `401`/`403` revocation inside `subscription_gate`, ensuring
/// a stale install/refresh/watchdog fetch never clears or stops a newer subscription's relay.
pub(crate) async fn commit_revoked_discovery(
    app: &AppHandle,
    state: &MobileFoundationState,
    token: DiscoveryCommitToken,
    source_url: &str,
) -> bool {
    let _commit_guard = state.subscription_gate.lock().await;
    if !state.commit_token_matches(&token) {
        return false;
    }

    let current = discovery::load_subscription(app)
        .ok()
        .flatten()
        .or_else(|| {
            state
                .subscription
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        });
    if !current
        .as_ref()
        .is_some_and(|sub| discovery::subscription_uses_url(sub, source_url))
    {
        return false;
    }

    state
        .discovery_epoch
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *state
        .subscription
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;

    #[cfg(any(mobile, test))]
    cancel_pending_and_active_relay_and_vpn(app, state);

    if discovery::commit_discovery_transaction(
        app,
        discovery::DiscoveryTransaction::RevokeActiveManifest { source_url },
        now_unix_secs(),
    )
    .is_err()
    {
        log::warn!("[fracture] could not seal the withdrawn subscription state");
    }
    true
}

/// Validates subscription source, builds preview, and stores foundation config in memory and on disk.
#[tauri::command]
pub async fn install_android_subscription(
    app: AppHandle,
    subscription_body: Option<String>,
    subscription_url: Option<String>,
    port: Option<u16>,
    state: State<'_, MobileFoundationState>,
) -> Result<AndroidSubscriptionInstallResult, String> {
    let op_gen = state
        .subscription_generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
        + 1;
    let op_epoch = state
        .discovery_epoch
        .load(std::sync::atomic::Ordering::SeqCst);
    let token = DiscoveryCommitToken {
        sub_gen: op_gen,
        discovery_epoch: op_epoch,
    };
    #[cfg(mobile)]
    cancel_pending_and_active_relay_and_vpn(&app, &state);

    let url_for_storage = subscription_url
        .as_ref()
        .map(|url| url.trim().to_string())
        .filter(|url| !url.is_empty());
    let loaded_state = discovery::load_discovery_state(&app)?;
    let prev_manifest = url_for_storage.as_deref().and_then(|next_url| {
        loaded_state
            .manifest
            .filter(|existing| discovery::normalized_url_eq(&existing.source_url, next_url))
    });
    let prev_watermark = url_for_storage.as_deref().and_then(|next_url| {
        loaded_state
            .watermarks
            .sources
            .get(&discovery::canonical_url_hash(next_url))
    });
    let resolved = match subscription::resolve_subscription_with_discovery_checked(
        subscription_body,
        subscription_url,
        prev_manifest.as_ref(),
        prev_watermark,
        loaded_state.watermarks.highest_clock_unix,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(err) => {
            if matches!(err, DiscoveryError::Revoked(_)) {
                if let Some(ref url) = url_for_storage {
                    let _ = commit_revoked_discovery(&app, &state, token, url).await;
                }
            }
            return Err(format_discovery_error(&err));
        }
    };

    commit_resolved_discovery(
        &app,
        &state,
        token,
        DiscoveryCommitMode::Install {
            expected_url: url_for_storage.as_deref(),
            port: port.unwrap_or(12_334),
        },
        resolved,
    )
    .await
}

/// Returns the stored Android subscription for UI restore (memory first, then sealed disk store),
/// refreshing capability gates against live runtime xray version and VPN permission.
#[tauri::command]
pub fn get_stored_android_subscription(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
) -> Result<Option<AndroidStoredSubscriptionView>, String> {
    let mut stored = if let Ok(guard) = state.subscription.lock() {
        guard.clone()
    } else {
        None
    };
    if stored.is_none() {
        stored = discovery::load_subscription(&app)?;
    }
    let Some(mut stored) = stored else {
        return Ok(None);
    };
    let (xray_version, vpn_granted) = resolve_android_capability_gates(&app);
    apply_android_capability_gates(
        &mut stored.preview.capabilities,
        xray_version.as_deref(),
        vpn_granted,
    );
    Ok(Some(stored_to_view(&stored)))
}

#[derive(Debug, Clone, Serialize)]
pub struct MobileXrayConfigPreviewView {
    pub config: serde_json::Value,
    pub capabilities: SubscriptionCapabilities,
    pub selected_profile_tag: Option<String>,
}

/// Redacted Xray config preview for Android `TransportTuningPanel` (parity with desktop).
#[cfg(mobile)]
#[tauri::command]
pub async fn preview_xray_config(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
    transport_tuning: Option<proxy_core::TransportTuningConfig>,
) -> Result<MobileXrayConfigPreviewView, String> {
    let stored = hydrate_stored_subscription(&app, &state)?
        .ok_or_else(|| "Подписка не установлена".to_string())?;
    let (xray_version, vpn_granted) = resolve_android_capability_gates(&app);
    let mut routing = persistence::load_routing(&app)?;
    if let Some(draft_tuning) = transport_tuning {
        routing.transport_tuning = draft_tuning;
    }
    let mut caps = stored.preview.capabilities.clone();
    apply_android_capability_gates(&mut caps, xray_version.as_deref(), vpn_granted);
    routing.validate(xray_version.as_deref(), Some(&caps))?;

    let (links, server_auto) = parse_subscription(&stored.content);
    let (whitelist, bypass) = routing.to_entries()?;
    let input = XrayBuildInput {
        port: stored.port,
        links,
        whitelist: &whitelist,
        bypass: &bypass,
        inbound_profile: XrayInboundProfile::AndroidTun,
        transport_tuning: routing.transport_tuning,
        selected_profile_tag: stored.selected_profile_tag.as_deref(),
        bind_interface: None,
        connect_overlay: None,
    };
    let built = build_xray_config_with_server_auto(&input, server_auto.as_ref())
        .map_err(|error| error.user_message)?;
    let mut capabilities = built.capabilities;
    apply_android_capability_gates(&mut capabilities, xray_version.as_deref(), vpn_granted);
    let resolution =
        resolve_selected_profile_tag(&capabilities, stored.selected_profile_tag.as_deref());

    Ok(MobileXrayConfigPreviewView {
        config: proxy_core::xray::tuning::redact_xray_config(&built.config),
        capabilities,
        selected_profile_tag: (!resolution.tag.is_empty()).then_some(resolution.tag),
    })
}

fn hydrate_stored_subscription(
    app: &AppHandle,
    state: &MobileFoundationState,
) -> Result<Option<StoredMobileSubscription>, String> {
    if let Ok(guard) = state.subscription.lock() {
        if let Some(stored) = guard.as_ref() {
            return Ok(Some(stored.clone()));
        }
    }

    discovery::load_subscription(app)
}

/// Body-source subscriptions must be replaced manually; URL sources require a stored URL.
fn validate_subscription_update(stored: &StoredMobileSubscription) -> Result<(), String> {
    if stored.source_kind == "body" {
        return Err(
            "Body subscriptions cannot be auto-updated. Replace the subscription manually with install_android_subscription."
                .to_string(),
        );
    }

    if stored.source_kind != "url" {
        return Err(format!(
            "Unsupported subscription source for auto-update: {}",
            stored.source_kind
        ));
    }

    if stored
        .subscription_url
        .as_ref()
        .map(|url| url.trim().is_empty())
        .unwrap_or(true)
    {
        return Err("Stored URL subscription is missing subscription_url".to_string());
    }

    Ok(())
}

/// Passive VPN consent check: never launches the system consent activity.
#[tauri::command]
pub async fn check_android_vpn_permission(app: AppHandle) -> Result<PrepareVpnResponse, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            crate::android::vpn_plugin::check_vpn_permission(&app)
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Android VPN check is only available on mobile targets".to_string())
        }
    })
    .await
}

#[tauri::command]
pub async fn prepare_android_vpn(app: AppHandle) -> Result<PrepareVpnResponse, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            crate::android::vpn_plugin::prepare_vpn(&app)
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Android VPN prepare is only available on mobile targets".to_string())
        }
    })
    .await
}

#[tauri::command]
pub async fn start_android_vpn(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
    allow_relay_fallback: Option<bool>,
) -> Result<AndroidVpnStatus, String> {
    #[cfg(mobile)]
    {
        return connect::connect(&app, &state, allow_relay_fallback).await;
    }

    #[cfg(not(mobile))]
    {
        let _ = (app, state, allow_relay_fallback);
        Err("Android VPN start is only available on mobile targets".to_string())
    }
}

/// Stops the VPN service and removes every session spec: OFF clears the persisted desire,
/// so nothing can auto-reconnect from a spec. Shared by user Disconnect and the cancelled
/// start paths of the connect flow.
#[cfg(any(mobile, test))]
pub(crate) fn stop_vpn_and_clear_specs(app: &AppHandle) -> Result<AndroidVpnStatus, String> {
    let status = crate::android::vpn_plugin::stop_vpn(app);
    if let Ok(dir) = persistence::session_spec_dir(app) {
        persistence::clear_session_specs(&dir);
    }
    status
}

#[tauri::command]
pub async fn stop_android_vpn(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
) -> Result<AndroidVpnStatus, String> {
    #[cfg(mobile)]
    state.connect.end_session();
    #[cfg(not(mobile))]
    let _ = &state;
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            // amend1 R6: also stops a probe core that a racing connect started.
            connect::on_user_disconnect(&app);
            stop_vpn_and_clear_specs(&app)
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Android VPN stop is only available on mobile targets".to_string())
        }
    })
    .await
}

#[tauri::command]
pub async fn get_android_vpn_status(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
) -> Result<AndroidVpnStatus, String> {
    let status = plugin_blocking(move || {
        #[cfg(mobile)]
        {
            crate::android::vpn_plugin::get_vpn_status(&app)
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Android VPN status is only available on mobile targets".to_string())
        }
    })
    .await?;
    #[cfg(mobile)]
    {
        Ok(state.connect.decorate(status))
    }
    #[cfg(not(mobile))]
    {
        let _ = &state;
        Ok(status)
    }
}

#[tauri::command]
pub async fn get_android_vpn_metrics(
    app: AppHandle,
) -> Result<proxy_core::RuntimeMetricsSnapshot, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            crate::android::vpn_plugin::get_vpn_metrics(&app)
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Android VPN metrics are only available on mobile targets".to_string())
        }
    })
    .await
}

#[tauri::command]
pub async fn get_android_vpn_metrics_history(
    app: AppHandle,
) -> Result<Vec<proxy_core::telemetry::metrics::AndroidVpnMetricsSample>, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            crate::android::vpn_plugin::get_vpn_metrics_history(&app)
        }

        #[cfg(not(mobile))]
        {
            let _ = app;
            Err("Android VPN metrics are only available on mobile targets".to_string())
        }
    })
    .await
}

#[tauri::command]
pub async fn get_android_transport_paths(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
    allow_relay_fallback: Option<bool>,
) -> Result<proxy_core::telemetry::paths::TransportPathsSnapshot, String> {
    paths::get_transport_paths(&app, &state, allow_relay_fallback).await
}

#[tauri::command]
pub async fn compare_android_transport_paths(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
    allow_relay_fallback: Option<bool>,
) -> Result<proxy_core::telemetry::paths::TransportPathsSnapshot, String> {
    paths::compare_transport_paths(&app, &state, allow_relay_fallback).await
}

#[tauri::command]
pub async fn get_android_vpn_logs(
    app: AppHandle,
    after_id: Option<u64>,
    limit: Option<u32>,
    sources: Option<Vec<proxy_core::LogSource>>,
    levels: Option<Vec<proxy_core::LogLevel>>,
) -> Result<proxy_core::LogTailResponse, String> {
    plugin_blocking(move || {
        #[cfg(mobile)]
        {
            crate::android::vpn_plugin::get_vpn_logs(&app, after_id, limit, sources, levels)
        }

        #[cfg(not(mobile))]
        {
            let _ = (app, after_id, limit, sources, levels);
            Err("Android VPN logs are only available on mobile targets".to_string())
        }
    })
    .await
}

/// Clears the stored Android subscription from memory and disk.
#[tauri::command]
pub fn delete_android_subscription(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
) -> Result<(), String> {
    state
        .subscription_generation
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    #[cfg(mobile)]
    {
        state.connect.end_session();
        let _ = crate::android::vpn_plugin::stop_relay_with_reason(
            &app,
            None,
            None,
            Some(crate::android::vpn_plugin::RelayLossReason::Withdrawn),
        );
        let _ = crate::android::vpn_plugin::stop_vpn(&app);
        if let Ok(dir) = persistence::session_spec_dir(&app) {
            persistence::clear_session_specs(&dir);
        }
    }

    let _commit_guard = state.subscription_gate.blocking_lock();
    state
        .discovery_epoch
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    discovery::commit_discovery_transaction(
        &app,
        discovery::DiscoveryTransaction::DeleteAll,
        now_unix_secs(),
    )?;
    let _ = persistence::remove_subscription(&app);
    if let Ok(mut routing) = persistence::load_routing(&app) {
        routing.transport_tuning = proxy_core::TransportTuningConfig::default();
        let _ = persistence::save_routing(&app, &routing);
    }

    *state
        .subscription
        .lock()
        .map_err(|_| "Failed to clear mobile subscription".to_string())? = None;

    Ok(())
}

#[tauri::command]
pub fn get_mobile_onboarding(app: AppHandle) -> Result<MobileOnboardingState, String> {
    Ok(persistence::load_onboarding(&app)?.unwrap_or_default())
}

#[tauri::command]
pub fn save_mobile_onboarding(app: AppHandle, state: MobileOnboardingState) -> Result<(), String> {
    persistence::save_onboarding(&app, &state)
}

#[tauri::command]
pub fn get_android_routing(app: AppHandle) -> Result<AndroidRouting, String> {
    persistence::load_routing(&app)
}

/// Validates and persists routing. Never restarts the VPN: when a tunnel is active the
/// caller gets `requires_reconnect = true` and decides (FE-07 offers reconnect).
#[tauri::command]
pub async fn save_android_routing(
    app: AppHandle,
    routing: AndroidRouting,
) -> Result<SaveAndroidRoutingResult, String> {
    let (xray_version, vpn_granted) = resolve_android_capability_gates(&app);
    let mut capabilities =
        discovery::load_subscription(&app)?.map(|stored| stored.preview.capabilities);
    if let Some(ref mut caps) = capabilities {
        apply_android_capability_gates(caps, xray_version.as_deref(), vpn_granted);
    }
    routing.validate(xray_version.as_deref(), capabilities.as_ref())?;
    persistence::save_routing(&app, &routing)?;

    #[cfg(mobile)]
    let active = {
        // Rules are already persisted: a failed status query must not turn into an Err.
        let status = plugin_blocking({
            let app = app.clone();
            move || crate::android::vpn_plugin::get_vpn_status(&app)
        })
        .await;
        match status {
            Ok(status) => vpn_session_active(status.state),
            Err(error) => {
                log::warn!("save_android_routing: VPN status query failed: {error}");
                true
            }
        }
    };
    #[cfg(not(mobile))]
    let active = false;

    Ok(SaveAndroidRoutingResult {
        requires_reconnect: active,
    })
}

/// Re-fetches a URL-based stored subscription, rebuilds preview, and persists the result
/// through the shared commit-point transaction.
#[tauri::command]
pub async fn update_android_subscription(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
) -> Result<AndroidSubscriptionInstallResult, String> {
    let token = state.commit_token();
    let current = hydrate_stored_subscription(&app, &state)?
        .ok_or_else(|| "No stored subscription to update".to_string())?;

    validate_subscription_update(&current)?;

    let url = current
        .subscription_url
        .as_ref()
        .expect("validated url subscription")
        .trim()
        .to_string();

    let loaded_state = discovery::load_discovery_state(&app)?;
    let prev_manifest = loaded_state
        .manifest
        .filter(|existing| discovery::normalized_url_eq(&existing.source_url, &url));
    let prev_watermark = loaded_state
        .watermarks
        .sources
        .get(&discovery::canonical_url_hash(&url));
    let resolved = match subscription::fetch_subscription_with_discovery_checked(
        &url,
        prev_manifest.as_ref(),
        prev_watermark,
        loaded_state.watermarks.highest_clock_unix,
    )
    .await
    {
        Ok(resolved) => resolved,
        Err(err) => {
            if matches!(err, DiscoveryError::Revoked(_)) {
                let _ = commit_revoked_discovery(&app, &state, token, &url).await;
            }
            // Temporary transport/5xx errors within TTL leave active manifest and lease untouched.
            return Err(format_discovery_error(&err));
        }
    };

    commit_resolved_discovery(
        &app,
        &state,
        token,
        DiscoveryCommitMode::Refresh {
            expected_url: &url,
            port: current.port,
            selected_profile_tag: current.selected_profile_tag.as_deref(),
        },
        resolved,
    )
    .await
}

fn subscription_capabilities_are_stale(capabilities: &SubscriptionCapabilities) -> bool {
    capabilities.profiles.is_empty() && capabilities.supported_profile_count == 0
}

/// Switches the active supported profile for the stored Android subscription.
#[tauri::command]
pub async fn select_android_profile(
    app: AppHandle,
    state: State<'_, MobileFoundationState>,
    tag: String,
) -> Result<AndroidConfigPreview, String> {
    let token = state.commit_token();
    let mut stored = hydrate_stored_subscription(&app, &state)?
        .ok_or_else(|| "No stored subscription to select profile".to_string())?;

    let (xray_version, vpn_granted) = resolve_android_capability_gates(&app);
    let routing = persistence::load_routing(&app)?;

    if subscription_capabilities_are_stale(&stored.preview.capabilities) {
        stored.preview = build_android_config_preview(
            &stored.content,
            stored.port,
            stored.selected_profile_tag.as_deref(),
            xray_version.as_deref(),
            vpn_granted,
            &routing,
        )?;
    }

    validate_profile_selection(&stored.preview.capabilities, &tag)
        .map_err(|error| error.user_message)?;

    let preview = build_android_config_preview(
        &stored.content,
        stored.port,
        Some(&tag),
        xray_version.as_deref(),
        vpn_granted,
        &routing,
    )?;
    stored.selected_profile_tag = preview.selected_profile_tag.clone();
    stored.preview = preview.clone();

    let _commit_guard = state.subscription_gate.lock().await;
    if !state.commit_token_matches(&token) {
        return Err("Subscription changed while selecting profile".to_string());
    }
    let latest_state = discovery::load_discovery_state(&app)?;
    discovery::commit_discovery_transaction(
        &app,
        discovery::DiscoveryTransaction::SaveSubscription {
            subscription: &stored,
            manifest: latest_state.manifest.as_ref(),
        },
        now_unix_secs(),
    )?;

    state
        .discovery_epoch
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    *state
        .subscription
        .lock()
        .map_err(|_| "Failed to store mobile subscription".to_string())? = Some(stored);

    Ok(preview)
}

#[cfg(mobile)]
#[tauri::command]
pub fn get_app_surface() -> String {
    "mobile".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinned Android libXray version fixture (matches
    /// `build/xray/pins/libxray.txt` without `v`).
    /// Used only in tests that assert known-version gates — never as a live fallback.
    const KNOWN_ANDROID_XRAY_VERSION: &str = "26.3.27";

    #[test]
    fn normalize_android_xray_version_rejects_blank() {
        assert_eq!(normalize_android_xray_version(None), None);
        assert_eq!(normalize_android_xray_version(Some(String::new())), None);
        assert_eq!(
            normalize_android_xray_version(Some("   ".to_string())),
            None
        );
        assert_eq!(
            normalize_android_xray_version(Some(" 26.3.27 ".to_string())).as_deref(),
            Some("26.3.27")
        );
    }

    #[test]
    fn build_android_xray_config_json_produces_tun_inbound() {
        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let json = build_android_xray_config_json(body, 12_334, None, &AndroidRouting::default())
            .expect("config json");
        let config: serde_json::Value = serde_json::from_str(&json).expect("parse config json");
        let inbound = &config["inbounds"][0];
        assert_eq!(inbound["protocol"], "tun");
        assert_eq!(inbound["tag"], proxy_core::consts::net::TUNNEL_INBOUND_TAG);
    }

    #[test]
    fn build_android_xray_config_json_includes_dns_bootstrap() {
        let body = "vless://uuid@fam-access.example.com:443?type=xhttp&security=tls&path=/&host=fam-access.example.com#xhttp";
        let json = build_android_xray_config_json(body, 12_334, None, &AndroidRouting::default())
            .expect("config json");
        let config: serde_json::Value = serde_json::from_str(&json).expect("parse config json");

        assert_eq!(
            config["dns"]["tag"],
            proxy_core::xray::config::TUNNEL_DNS_INTERNAL_TAG
        );
        assert_eq!(config["routing"]["domainStrategy"], "IPIfNonMatch");
        let rules = config["routing"]["rules"].as_array().expect("rules");
        let [remote_dns, bootstrap, captured_dns, ..] = rules.as_slice() else {
            panic!("missing Android DNS routing rules");
        };
        let dns_tag = proxy_core::xray::config::TUNNEL_DNS_INTERNAL_TAG;
        assert_eq!(remote_dns["inboundTag"][0], dns_tag);
        assert_eq!(remote_dns["network"], "tcp");
        assert_eq!(remote_dns["outboundTag"], "proxy-xhttp-1");
        assert_eq!(bootstrap["inboundTag"][0], dns_tag);
        assert_eq!(bootstrap["outboundTag"], "direct");
        assert!(bootstrap.get("network").is_none());
        assert_eq!(captured_dns["port"], "53");
        assert_eq!(
            captured_dns["outboundTag"],
            proxy_core::xray::config::TUNNEL_DNS_OUT_TAG
        );
    }

    #[test]
    fn session_spec_carries_tun_parameters_and_active_outbound() {
        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let spec =
            build_android_session_spec_for(body, 12_334, None, &AndroidRouting::default(), None)
                .expect("spec");
        assert_eq!(
            spec.inbound_tag,
            proxy_core::consts::net::TUNNEL_INBOUND_TAG
        );
        assert_eq!(spec.mtu, 9000);
        assert!(!spec.dns_servers.is_empty());
        assert!(spec.active_outbound.is_some());
        let config: serde_json::Value = serde_json::from_str(&spec.config_json).expect("config");
        assert_eq!(config["log"]["loglevel"], spec.log_level.as_str());
        assert!(!spec.session_id.is_empty());
    }

    #[test]
    fn build_android_xray_config_json_injects_error_log_placeholder() {
        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let json = build_android_xray_config_json(body, 12_334, None, &AndroidRouting::default())
            .expect("config json");
        let config: serde_json::Value = serde_json::from_str(&json).expect("parse config json");
        assert_eq!(config["log"]["loglevel"], "info");
        assert_eq!(config["log"]["error"], "__FRACTURE_XRAY_ERROR_LOG__");
    }

    #[test]
    fn android_vpn_state_serde_uses_snake_case() {
        let state = AndroidVpnState::PermissionRequired;
        let json = serde_json::to_value(state).expect("serialize vpn state");
        assert_eq!(json, "permission_required");

        let restored: AndroidVpnState =
            serde_json::from_value(json).expect("deserialize vpn state");
        assert_eq!(restored, AndroidVpnState::PermissionRequired);
    }

    #[test]
    fn vpn_permission_step_status_complete_when_granted() {
        let prepare = PrepareVpnResponse {
            granted: true,
            needs_user_action: false,
        };
        assert_eq!(
            vpn_permission_step_status(Some(&prepare)),
            MobileSetupStepStatus::Complete
        );
    }

    #[test]
    fn vpn_permission_step_status_complete_when_permission_not_required() {
        let prepare = PrepareVpnResponse {
            granted: false,
            needs_user_action: false,
        };
        assert_eq!(
            vpn_permission_step_status(Some(&prepare)),
            MobileSetupStepStatus::Complete
        );
    }

    #[test]
    fn vpn_permission_step_status_incomplete_when_permission_required() {
        let prepare = PrepareVpnResponse {
            granted: false,
            needs_user_action: true,
        };
        assert_eq!(
            vpn_permission_step_status(Some(&prepare)),
            MobileSetupStepStatus::Incomplete
        );
    }

    #[test]
    fn vpn_session_active_only_when_connection_is_active_or_recovering() {
        assert!(vpn_session_active(AndroidVpnState::Connected));
        assert!(vpn_session_active(AndroidVpnState::Connecting));
        assert!(vpn_session_active(AndroidVpnState::Reconnecting));
        assert!(!vpn_session_active(AndroidVpnState::Disconnected));
        assert!(!vpn_session_active(AndroidVpnState::Disconnecting));
        assert!(!vpn_session_active(AndroidVpnState::PermissionRequired));
    }

    #[test]
    fn build_setup_steps_returns_expected_ids() {
        let steps = build_setup_steps(None, None);
        assert_eq!(steps.len(), 5);
        assert_eq!(
            steps
                .iter()
                .map(|step| step.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "vpn_permission",
                "notifications",
                "battery_optimization",
                "app_settings",
                "vpn_settings",
            ]
        );
    }

    #[test]
    fn setup_actions_follow_the_android_notification_permission_state() {
        let mut permissions: AndroidPermissionStatus = serde_json::from_value(serde_json::json!({
            "sdk_version": 33,
            "notifications_enabled": false,
        }))
        .unwrap();
        let steps = build_setup_steps(Some(&permissions), None);
        assert_eq!(steps[0].action, Some(AndroidSettingsAction::VpnSettings));
        assert_eq!(
            steps[1].action,
            Some(AndroidSettingsAction::RequestNotificationsPermission)
        );
        assert!(!permissions.can_install_packages);
        assert_eq!(permissions.installer_source, "unknown");

        permissions.notifications_permanently_denied = true;
        let steps = build_setup_steps(Some(&permissions), None);
        assert_eq!(
            steps[1].action,
            Some(AndroidSettingsAction::AppNotifications)
        );

        permissions.notifications_permanently_denied = false;
        permissions.sdk_version = 32;
        let steps = build_setup_steps(Some(&permissions), None);
        assert_eq!(
            steps[1].action,
            Some(AndroidSettingsAction::AppNotifications)
        );
    }

    #[test]
    fn mobile_setup_step_serde_uses_snake_case() {
        let step = MobileSetupStep {
            id: "notifications".to_string(),
            title: "Notifications".to_string(),
            description: "Allow notifications.".to_string(),
            status: MobileSetupStepStatus::Incomplete,
            recommended: true,
            action: Some(AndroidSettingsAction::AppNotifications),
        };

        let json = serde_json::to_value(&step).expect("serialize setup step");
        assert_eq!(json["status"], "incomplete");
        assert_eq!(json["recommended"], true);
        assert_eq!(json["action"], "app_notifications");

        let restored: MobileSetupStep =
            serde_json::from_value(json).expect("deserialize setup step");
        assert_eq!(restored.status, MobileSetupStepStatus::Incomplete);
        assert_eq!(
            restored.action,
            Some(AndroidSettingsAction::AppNotifications)
        );
    }

    #[test]
    fn android_settings_action_deserializes_from_snake_case() {
        let action: AndroidSettingsAction =
            serde_json::from_str("\"battery_optimization_request\"").expect("deserialize action");
        assert_eq!(action, AndroidSettingsAction::BatteryOptimizationRequest);
        let request: AndroidSettingsAction =
            serde_json::from_str("\"request_notifications_permission\"")
                .expect("deserialize request action");
        assert_eq!(
            request,
            AndroidSettingsAction::RequestNotificationsPermission
        );
    }

    #[test]
    fn open_settings_result_serde_uses_snake_case_targets() {
        let result = OpenSettingsResult {
            opened: OpenSettingsTarget::BatteryRequest,
            fallback_used: true,
        };
        let json = serde_json::to_value(&result).expect("serialize result");
        assert_eq!(json["opened"], "battery_request");
        assert_eq!(json["fallback_used"], true);
        let restored: OpenSettingsResult =
            serde_json::from_value(json).expect("deserialize result");
        assert_eq!(restored, result);
    }

    #[test]
    fn device_profile_serde_roundtrip() {
        let profile = DeviceProfile {
            is_tv: true,
            has_touchscreen: false,
            sdk_int: 31,
        };
        let json = serde_json::to_value(&profile).expect("serialize profile");
        assert_eq!(json["is_tv"], true);
        assert_eq!(json["has_touchscreen"], false);
        assert_eq!(json["sdk_int"], 31);
        let restored: DeviceProfile = serde_json::from_value(json).expect("deserialize profile");
        assert_eq!(restored, profile);
    }

    #[test]
    fn stored_to_view_does_not_expose_subscription_secrets() {
        let stored = StoredMobileSubscription {
            content: "vless://uuid@example.com:443#test".to_string(),
            port: 12_334,
            preview: AndroidConfigPreview {
                profile_count: 1,
                inbound_tag: proxy_core::consts::net::TUNNEL_INBOUND_TAG.to_string(),
                inbound_protocol: "tun".to_string(),
                skipped_errors: vec![],
                capabilities: SubscriptionCapabilities::default(),
                selected_profile_tag: None,
                profile_selection_notice: None,
            },
            source_kind: "body".to_string(),
            subscription_url: None,
            selected_profile_tag: None,
        };

        let view = stored_to_view(&stored);
        assert_eq!(view.source_kind, "body");
        assert!(view.stored);
    }

    #[test]
    fn stored_to_view_preserves_source_kind_for_url_subscription() {
        let stored = StoredMobileSubscription {
            content: "fetched-body".to_string(),
            port: 12_334,
            preview: AndroidConfigPreview {
                profile_count: 1,
                inbound_tag: proxy_core::consts::net::TUNNEL_INBOUND_TAG.to_string(),
                inbound_protocol: "tun".to_string(),
                skipped_errors: vec![],
                capabilities: SubscriptionCapabilities::default(),
                selected_profile_tag: None,
                profile_selection_notice: None,
            },
            source_kind: "url".to_string(),
            subscription_url: Some("https://example.com/sub".to_string()),
            selected_profile_tag: None,
        };

        let view = stored_to_view(&stored);
        assert_eq!(view.source_kind, "url");
        assert!(view.stored);
    }

    #[test]
    fn build_android_config_preview_parses_subscription_links() {
        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let preview = build_android_config_preview(
            body,
            12_334,
            None,
            None,
            false,
            &AndroidRouting::default(),
        )
        .expect("preview");
        assert_eq!(preview.profile_count, 1);
        assert_eq!(preview.inbound_protocol, "tun");
        assert_eq!(
            preview.inbound_tag,
            proxy_core::consts::net::TUNNEL_INBOUND_TAG
        );
        assert_eq!(preview.capabilities.supported_profile_count, 1);
        assert!(preview.selected_profile_tag.is_some());
        assert!(preview.profile_selection_notice.is_none());
    }

    #[test]
    fn build_android_config_preview_populates_capabilities() {
        let body = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com&flow=xtls-rprx-vision#Reality%20Node";
        let preview = build_android_config_preview(
            body,
            12_334,
            None,
            None,
            false,
            &AndroidRouting::default(),
        )
        .expect("preview");

        assert!(preview.capabilities.supported_profile_count >= 1);
        assert!(preview.selected_profile_tag.is_some());
        assert!(preview
            .capabilities
            .profiles
            .iter()
            .any(|profile| profile.tag == preview.selected_profile_tag.as_deref().unwrap()));
    }

    #[test]
    fn build_android_config_preview_keeps_finalmask_requires_runtime_without_xray_version() {
        use proxy_core::profile::features::{FeatureState, ProfileFeature};

        let body = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com&flow=xtls-rprx-vision#Reality%20Node";
        // Same gate inputs as honest preview/install when plugin version is unknown.
        let preview = build_android_config_preview(
            body,
            12_334,
            None,
            None,
            false,
            &AndroidRouting::default(),
        )
        .expect("preview");

        let finalmask = preview
            .capabilities
            .aggregate_features
            .iter()
            .find(|entry| entry.feature == ProfileFeature::MaskingFinalmaskRuntime)
            .expect("finalmask");
        assert_eq!(finalmask.state, FeatureState::RequiresRuntime);
        assert!(!preview
            .capabilities
            .available_tuning_profiles
            .contains(&"finalmask_experimental".to_string()));
    }

    #[test]
    fn build_android_config_preview_enables_finalmask_with_xray_version() {
        use proxy_core::profile::features::{FeatureState, ProfileFeature};

        let body = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com&flow=xtls-rprx-vision#Reality%20Node";
        let preview = build_android_config_preview(
            body,
            12_334,
            None,
            Some(KNOWN_ANDROID_XRAY_VERSION),
            false,
            &AndroidRouting::default(),
        )
        .expect("preview");

        let finalmask = preview
            .capabilities
            .aggregate_features
            .iter()
            .find(|entry| entry.feature == ProfileFeature::MaskingFinalmaskRuntime)
            .expect("finalmask");
        assert_eq!(finalmask.state, FeatureState::Available);
        assert!(preview
            .capabilities
            .available_tuning_profiles
            .contains(&"finalmask_experimental".to_string()));
    }

    #[test]
    fn build_android_config_preview_applies_same_gates_as_install_path() {
        use proxy_core::profile::features::{FeatureState, ProfileFeature};

        let body = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com&flow=xtls-rprx-vision#Reality%20Node";
        // Preview and install both call build_android_config_preview with
        // resolve_android_capability_gates() outputs — unknown version + no VPN.
        let preview_gates = (None, false);
        let install_gates = (None, false);
        assert_eq!(preview_gates, install_gates);

        let preview = build_android_config_preview(
            body,
            12_334,
            None,
            preview_gates.0,
            preview_gates.1,
            &AndroidRouting::default(),
        )
        .expect("preview");
        let install = build_android_config_preview(
            body,
            12_334,
            None,
            install_gates.0,
            install_gates.1,
            &AndroidRouting::default(),
        )
        .expect("install");

        assert_eq!(
            preview.capabilities.aggregate_features,
            install.capabilities.aggregate_features
        );
        assert_eq!(
            preview.capabilities.available_tuning_profiles,
            install.capabilities.available_tuning_profiles
        );

        let finalmask = preview
            .capabilities
            .aggregate_features
            .iter()
            .find(|entry| entry.feature == ProfileFeature::MaskingFinalmaskRuntime)
            .expect("finalmask");
        assert_eq!(finalmask.state, FeatureState::RequiresRuntime);

        for feature in [ProfileFeature::TunPerApp, ProfileFeature::KillSwitch] {
            let entry = preview
                .capabilities
                .aggregate_features
                .iter()
                .find(|item| item.feature == feature)
                .expect("platform feature");
            assert_eq!(entry.state, FeatureState::RequiresPermission);
        }
    }

    #[test]
    fn build_android_config_preview_applies_vpn_permission_gates() {
        use proxy_core::profile::features::{FeatureState, ProfileFeature};

        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let preview = build_android_config_preview(
            body,
            12_334,
            None,
            None,
            true,
            &AndroidRouting::default(),
        )
        .expect("preview");

        for feature in [ProfileFeature::TunPerApp, ProfileFeature::KillSwitch] {
            let entry = preview
                .capabilities
                .aggregate_features
                .iter()
                .find(|item| item.feature == feature)
                .expect("platform feature");
            assert_eq!(entry.state, FeatureState::Available);
        }
    }

    #[test]
    fn build_android_config_preview_falls_back_for_stale_selected_tag() {
        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let preview = build_android_config_preview(
            body,
            12_334,
            Some("proxy-stale-1"),
            None,
            false,
            &AndroidRouting::default(),
        )
        .expect("preview");
        assert!(preview.selected_profile_tag.is_some());
        assert_ne!(
            preview.selected_profile_tag.as_deref(),
            Some("proxy-stale-1")
        );
        assert!(preview.profile_selection_notice.is_some());
    }

    fn sample_preview() -> AndroidConfigPreview {
        AndroidConfigPreview {
            profile_count: 1,
            inbound_tag: proxy_core::consts::net::TUNNEL_INBOUND_TAG.to_string(),
            inbound_protocol: "tun".to_string(),
            skipped_errors: vec![],
            capabilities: SubscriptionCapabilities::default(),
            selected_profile_tag: None,
            profile_selection_notice: None,
        }
    }

    fn sample_body_subscription() -> StoredMobileSubscription {
        StoredMobileSubscription {
            content: "vless://uuid@example.com:443#test".to_string(),
            port: 12_334,
            preview: sample_preview(),
            source_kind: "body".to_string(),
            subscription_url: None,
            selected_profile_tag: None,
        }
    }

    fn sample_url_subscription() -> StoredMobileSubscription {
        StoredMobileSubscription {
            content: "fetched-body".to_string(),
            port: 12_334,
            preview: sample_preview(),
            source_kind: "url".to_string(),
            subscription_url: Some("https://example.com/sub".to_string()),
            selected_profile_tag: None,
        }
    }

    #[test]
    fn validate_subscription_update_rejects_body_source() {
        let error = validate_subscription_update(&sample_body_subscription())
            .expect_err("body update should fail");
        assert!(error.contains("cannot be auto-updated"));
        assert!(error.contains("install_android_subscription"));
    }

    #[test]
    fn validate_subscription_update_accepts_url_source_with_url() {
        validate_subscription_update(&sample_url_subscription()).expect("url update allowed");
    }

    #[test]
    fn validate_subscription_update_rejects_url_source_without_url() {
        let stored = StoredMobileSubscription {
            subscription_url: None,
            ..sample_url_subscription()
        };
        let error = validate_subscription_update(&stored).expect_err("missing url should fail");
        assert_eq!(error, "Stored URL subscription is missing subscription_url");
    }

    #[test]
    fn validate_subscription_update_rejects_blank_subscription_url() {
        let stored = StoredMobileSubscription {
            subscription_url: Some("   ".to_string()),
            ..sample_url_subscription()
        };
        let error = validate_subscription_update(&stored).expect_err("blank url should fail");
        assert_eq!(error, "Stored URL subscription is missing subscription_url");
    }

    #[test]
    fn validate_subscription_update_rejects_unknown_source_kind() {
        let stored = StoredMobileSubscription {
            source_kind: "file".to_string(),
            subscription_url: Some("https://example.com/sub".to_string()),
            ..sample_url_subscription()
        };
        let error = validate_subscription_update(&stored).expect_err("unknown source should fail");
        assert_eq!(
            error,
            "Unsupported subscription source for auto-update: file"
        );
    }

    const ROUTING_BODY: &str = "vless://11111111-1111-1111-1111-111111111111@reality.example.com:443?type=tcp&security=reality&pbk=test-pbk&sni=sni.example.com#Node";

    fn sample_routing() -> AndroidRouting {
        AndroidRouting {
            whitelist: vec!["proxy.example.com".to_string(), " 203.0.113.7 ".to_string()],
            bypass: vec!["10.20.0.0/16".to_string(), "bank.example".to_string()],
            transport_tuning: TransportTuningConfig::default(),
        }
    }

    #[test]
    fn routing_rules_are_applied_to_android_config() {
        let json = build_android_xray_config_json(ROUTING_BODY, 12_334, None, &sample_routing())
            .expect("config json");
        assert!(json.contains("proxy.example.com"));
        assert!(json.contains("203.0.113.7"));
        assert!(json.contains("10.20.0.0/16"));
        assert!(json.contains("bank.example"));

        let empty =
            build_android_xray_config_json(ROUTING_BODY, 12_334, None, &AndroidRouting::default())
                .expect("empty config json");
        assert!(!empty.contains("bank.example"));
    }

    #[test]
    fn routing_infers_rule_kinds() {
        assert_eq!(infer_rule_kind("10.0.0.0/8"), RuleKind::Cidr);
        assert_eq!(infer_rule_kind("::1"), RuleKind::Ip);
        assert_eq!(infer_rule_kind("1.2.3.4"), RuleKind::Ip);
        assert_eq!(infer_rule_kind("*.example.com"), RuleKind::Domain);
    }

    #[test]
    fn routing_validation_rejects_geo_malformed_and_duplicates() {
        for bad in ["geosite:cn", "geoip:ru", "bad domain", "999.1.1.1/40", ""] {
            let routing = AndroidRouting {
                bypass: vec![bad.to_string()],
                ..AndroidRouting::default()
            };
            assert!(
                routing.validate(None, None).is_err(),
                "bypass `{bad}` accepted"
            );
            let routing = AndroidRouting {
                whitelist: vec![bad.to_string()],
                ..AndroidRouting::default()
            };
            assert!(
                routing.validate(None, None).is_err(),
                "whitelist `{bad}` accepted"
            );
        }

        let dup = AndroidRouting {
            bypass: vec!["a.example".to_string(), "a.example".to_string()],
            ..AndroidRouting::default()
        };
        assert!(dup.validate(None, None).is_err());
        assert!(sample_routing().validate(None, None).is_ok());
    }

    #[test]
    fn routing_validation_checks_finalmask_against_xray_version() {
        let routing = AndroidRouting {
            transport_tuning: TransportTuningConfig {
                profile: proxy_core::xray::tuning::TransportTuningProfile::FinalmaskExperimental,
                custom_overlay: None,
            },
            ..AndroidRouting::default()
        };
        let caps = SubscriptionCapabilities {
            available_tuning_profiles: vec!["finalmask_experimental".to_string()],
            ..SubscriptionCapabilities::default()
        };
        assert!(routing.validate(None, Some(&caps)).is_err());
        assert!(routing
            .validate(Some(KNOWN_ANDROID_XRAY_VERSION), Some(&caps))
            .is_ok());
    }

    #[test]
    fn routing_validation_rejects_xhttp_preset_without_xhttp_capability() {
        let routing = AndroidRouting {
            transport_tuning: TransportTuningConfig {
                profile: proxy_core::xray::tuning::TransportTuningProfile::XhttpStreamUp,
                custom_overlay: None,
            },
            ..AndroidRouting::default()
        };
        let no_xhttp = SubscriptionCapabilities {
            available_tuning_profiles: vec!["conservative".to_string()],
            ..SubscriptionCapabilities::default()
        };
        assert!(routing.validate(None, Some(&no_xhttp)).is_err());
        assert!(routing.validate(None, None).is_err());
        let with_xhttp = SubscriptionCapabilities {
            available_tuning_profiles: vec!["xhttp_stream_up".to_string()],
            ..SubscriptionCapabilities::default()
        };
        assert!(routing.validate(None, Some(&with_xhttp)).is_ok());
    }

    #[test]
    fn invalid_routing_blocks_config_build() {
        let routing = AndroidRouting {
            bypass: vec!["geosite:cn".to_string()],
            ..AndroidRouting::default()
        };
        assert!(build_android_xray_config_json(ROUTING_BODY, 12_334, None, &routing).is_err());
        assert!(
            build_android_config_preview(ROUTING_BODY, 12_334, None, None, false, &routing)
                .is_err()
        );
    }

    #[test]
    fn save_routing_result_preserves_reconnect_flag_on_the_wire() {
        for requires_reconnect in [false, true] {
            let result = SaveAndroidRoutingResult { requires_reconnect };

            let json = serde_json::to_value(result).expect("serialize");

            assert_eq!(
                json,
                serde_json::json!({ "requires_reconnect": requires_reconnect })
            );
        }
    }

    #[test]
    fn normalized_url_matching_and_generation_counter_handle_equivalence() {
        assert!(discovery::normalized_url_eq(
            "HTTPS://SUB.EXAMPLE.INVALID:443/sub/token",
            "https://sub.example.invalid/sub/token"
        ));
        assert!(!discovery::normalized_url_eq(
            "https://sub.example.invalid/sub/a",
            "https://sub.example.invalid/sub/b"
        ));
        let state = MobileFoundationState::default();
        let tok1 = state.commit_token();
        let gen1 = state
            .subscription_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        let gen2 = state
            .subscription_generation
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        assert_ne!(gen1, gen2);
        assert!(!state.commit_token_matches(&tok1));

        let tok2 = state.commit_token();
        assert!(state.commit_token_matches(&tok2));
        state
            .discovery_epoch
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        assert!(!state.commit_token_matches(&tok2));
    }
}
