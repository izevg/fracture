//! Inline Tauri mobile plugin bridge for Android VpnService + Xray TUN handoff.

use proxy_core::telemetry::metrics::AndroidVpnMetricsSample;
use proxy_core::{LogLevel, LogSource, LogTailResponse, RuntimeMetricsSnapshot};
use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
#[cfg(target_os = "android")]
use tauri::Manager;
use tauri::{AppHandle, Runtime};

pub use proxy_core::config::mobile::AndroidVpnState;

const ANDROID_VPN_LOG_LIMIT_MAX: u32 = 2_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct AndroidVpnStatus {
    pub state: AndroidVpnState,
    pub message: Option<String>,
    pub active_outbound: Option<String>,
    pub listening: bool,
    #[serde(default)]
    pub seq: u64,
    #[serde(default)]
    pub session_id: Option<String>,
    /// Read-only connect-method status, filled by Rust (never by Kotlin). canon.connect-carousel C8.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub connect_method: Option<proxy_core::xray::connect::ConnectMethodStatus>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct PrepareVpnResponse {
    pub granted: bool,
    pub needs_user_action: bool,
}

#[derive(Serialize)]
struct StartVpnRequest {
    /// Absolute path of the Rust-written `XraySessionSpec` JSON (0600, app-private).
    spec_path: String,
    relay_required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_lease: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_network_epoch: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_generation: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    relay_attempt_id: Option<i64>,
}

/// Typed relay ownership passed with `startVpn` so Kotlin never guesses relay necessity or
/// accepts an unowned delayed loss/start.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelayStartIntent {
    pub relay_required: bool,
    pub lease: Option<i64>,
    pub network_epoch: Option<i64>,
    pub generation: Option<u64>,
    pub attempt_id: Option<i64>,
}

/// Kotlin reject codes of `startProbeCore` (documented in `AndroidVpnPlugin.kt`).
pub const PROBE_REJECT_SESSION_ACTIVE: &str = "probe_session_active";
pub const PROBE_REJECT_ALREADY_RUNNING: &str = "probe_already_running";
pub const PROBE_REJECT_STOP_REQUESTED: &str = "probe_stop_requested";

/// Why the plugin refused or failed a probe-core command.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ProbeCoreError {
    /// A VPN session (or its start/teardown) is active: probe and session cores never overlap.
    #[error("a VPN session is active")]
    SessionActive,
    /// A previous probe core is still running.
    #[error("a probe core is already running")]
    AlreadyRunning,
    /// A `stopProbeCore` overtook this start on the probe executor (user Disconnect).
    #[error("a probe core stop was requested")]
    StopRequested,
    /// The core did not start or the bridge failed.
    #[error("probe core failed: {0}")]
    Failed(String),
}

impl ProbeCoreError {
    /// Maps a Kotlin reject code; unknown codes are a plain failure.
    #[must_use]
    pub fn from_reject(code: Option<&str>, message: String) -> Self {
        match code {
            Some(PROBE_REJECT_SESSION_ACTIVE) => Self::SessionActive,
            Some(PROBE_REJECT_ALREADY_RUNNING) => Self::AlreadyRunning,
            Some(PROBE_REJECT_STOP_REQUESTED) => Self::StopRequested,
            _ => Self::Failed(message),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StartProbeCoreRequest {
    /// Probe-core Xray JSON built by `proxy-core` (no tun inbound).
    config_json: String,
}

pub const RELAY_REJECT_UNAVAILABLE: &str = "relay_unavailable";
pub const RELAY_REJECT_PERMISSION_REQUIRED: &str = "permission_required";
pub const RELAY_REJECT_CANCELED: &str = "canceled";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayPrepareResult {
    pub lease: i64,
    pub generation: i64,
    pub network_epoch: i64,
    pub loopback_port: u16,
    #[serde(default)]
    pub attempt_id: Option<i64>,
    #[serde(default)]
    pub physical_endpoints: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayPrepareError {
    #[error("Relay runtime unavailable: {0}")]
    Unavailable(String),
    #[error("VPN permission required: {0}")]
    PermissionRequired(String),
    #[error("Relay preparation canceled: {0}")]
    Canceled(String),
    #[error("Relay preparation failed ({code:?}): {message}")]
    Failed {
        code: Option<String>,
        message: String,
    },
}

impl RelayPrepareError {
    #[must_use]
    pub fn from_reject(code: Option<&str>, message: String) -> Self {
        match code {
            Some(RELAY_REJECT_UNAVAILABLE) => Self::Unavailable(message),
            Some(RELAY_REJECT_PERMISSION_REQUIRED) => Self::PermissionRequired(message),
            Some(RELAY_REJECT_CANCELED) => Self::Canceled(message),
            other => Self::Failed {
                code: other.map(str::to_string),
                message,
            },
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PrepareRelayRequest {
    request_json: String,
    session_id: String,
    generation: u64,
    prepare_deadline_ms: u64,
    lease_deadline_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StopRelayRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    loss_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RelayLossReason {
    NetworkChanged,
    LeaseExpired,
    TransportLost,
    BootstrapUnavailable,
    DnsFailed,
    PeerIncompatible,
    EndpointBlocked,
    Withdrawn,
    PermissionRevoked,
    DeadlineExceeded,
    Canceled,
    InternalError,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelayStatusReply {
    pub active: bool,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub lease: Option<i64>,
    #[serde(default)]
    pub network_epoch: Option<i64>,
    #[serde(default)]
    pub last_loss_reason: Option<RelayLossReason>,
    #[serde(default)]
    pub last_loss_session_id: Option<String>,
    #[serde(default)]
    pub last_loss_generation: Option<i64>,
    #[serde(default)]
    pub last_loss_attempt_id: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct GetRelayStatusRequest {
    consume_loss: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SealedRelayBlob {
    pub format: String,
    // The Kotlin seal reply uses snake_case. The Kotlin unseal args use camelCase.
    #[serde(alias = "iv_b64")]
    pub iv_b64: String,
    #[serde(alias = "ciphertext_b64")]
    pub ciphertext_b64: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SealSecretRequest<'a> {
    plaintext_json: &'a str,
}

#[derive(Serialize)]
struct SetReconnectingRequest {
    /// A Rust-owned controlled reconnect is in flight: Kotlin publishes `reconnecting`
    /// instead of the transient stop/start states until a settled state arrives.
    reconnecting: bool,
}

#[derive(Serialize)]
struct GetVpnLogsRequest {
    #[serde(skip_serializing_if = "Option::is_none")]
    after_id: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sources: Option<Vec<LogSource>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels: Option<Vec<LogLevel>>,
}

pub struct AndroidVpnPlugin<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-vpn")
        .setup(|_app, _api| {
            #[cfg(target_os = "android")]
            {
                let handle =
                    _api.register_android_plugin("io.fracture.client.plugin", "AndroidVpnPlugin")?;
                _app.manage(AndroidVpnPlugin(handle));
            }
            Ok(())
        })
        .build()
}

pub fn check_vpn_permission<R: Runtime>(app: &AppHandle<R>) -> Result<PrepareVpnResponse, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin("checkVpnPermission", ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android VPN permission check is only available on Android".to_string())
    }
}

pub fn prepare_vpn<R: Runtime>(app: &AppHandle<R>) -> Result<PrepareVpnResponse, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin("prepareVpn", ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android VPN prepare is only available on Android".to_string())
    }
}

pub fn start_vpn<R: Runtime>(
    app: &AppHandle<R>,
    spec_path: &str,
) -> Result<AndroidVpnStatus, String> {
    start_vpn_with_relay(app, spec_path, RelayStartIntent::default())
}

pub fn start_vpn_with_relay<R: Runtime>(
    app: &AppHandle<R>,
    spec_path: &str,
    intent: RelayStartIntent,
) -> Result<AndroidVpnStatus, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin(
                "startVpn",
                StartVpnRequest {
                    spec_path: spec_path.to_string(),
                    relay_required: intent.relay_required,
                    relay_lease: intent.lease,
                    relay_network_epoch: intent.network_epoch,
                    relay_generation: intent.generation,
                    relay_attempt_id: intent.attempt_id,
                },
            )
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, spec_path, intent);
        Err("Android VPN start is only available on Android".to_string())
    }
}

pub fn stop_vpn<R: Runtime>(app: &AppHandle<R>) -> Result<AndroidVpnStatus, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin("stopVpn", ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android VPN stop is only available on Android".to_string())
    }
}

/// Marks (or unmarks) a controlled reconnect in the Kotlin status store (amend1 R4), so the
/// pushed `vpnStatusChanged` events never flash Disconnected between stop and restart.
pub fn set_reconnecting<R: Runtime>(app: &AppHandle<R>, reconnecting: bool) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;
        plugin
            .0
            .run_mobile_plugin::<serde_json::Value>(
                "setReconnecting",
                SetReconnectingRequest { reconnecting },
            )
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, reconnecting);
        Err("Reconnect marker is only available on Android".to_string())
    }
}

/// Starts the short-lived probe core on the Kotlin side (no VPN session).
pub fn start_probe_core<R: Runtime>(
    app: &AppHandle<R>,
    config_json: String,
) -> Result<(), ProbeCoreError> {
    #[cfg(target_os = "android")]
    {
        use tauri::plugin::mobile::PluginInvokeError;
        let plugin = app.try_state::<AndroidVpnPlugin<R>>().ok_or_else(|| {
            ProbeCoreError::Failed("Android VPN plugin is not initialized".into())
        })?;
        plugin
            .0
            .run_mobile_plugin::<serde_json::Value>(
                "startProbeCore",
                StartProbeCoreRequest { config_json },
            )
            .map(|_| ())
            .map_err(|error| match error {
                PluginInvokeError::InvokeRejected(rejected) => ProbeCoreError::from_reject(
                    rejected.code.as_deref(),
                    rejected.message.unwrap_or_default(),
                ),
                other => ProbeCoreError::Failed(other.to_string()),
            })
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, config_json);
        Err(ProbeCoreError::Failed(
            "Probe core is only available on Android".to_string(),
        ))
    }
}

/// Stops the probe core; idempotent on the Kotlin side.
pub fn stop_probe_core<R: Runtime>(app: &AppHandle<R>) -> Result<(), ProbeCoreError> {
    #[cfg(target_os = "android")]
    {
        let plugin = app.try_state::<AndroidVpnPlugin<R>>().ok_or_else(|| {
            ProbeCoreError::Failed("Android VPN plugin is not initialized".into())
        })?;
        plugin
            .0
            .run_mobile_plugin::<serde_json::Value>("stopProbeCore", ())
            .map(|_| ())
            .map_err(|error| ProbeCoreError::Failed(error.to_string()))
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err(ProbeCoreError::Failed(
            "Probe core is only available on Android".to_string(),
        ))
    }
}

/// Starts phase 1 of relay connection (`mobile.Mobile.Prepare`) inside the foreground service.
pub fn prepare_relay<R: Runtime>(
    app: &AppHandle<R>,
    request_json: String,
    session_id: String,
    generation: u64,
    prepare_deadline_ms: u64,
    lease_deadline_ms: u64,
) -> Result<RelayPrepareResult, RelayPrepareError> {
    #[cfg(target_os = "android")]
    {
        use tauri::plugin::mobile::PluginInvokeError;
        let plugin = app.try_state::<AndroidVpnPlugin<R>>().ok_or_else(|| {
            RelayPrepareError::Unavailable("Android VPN plugin is not initialized".into())
        })?;
        plugin
            .0
            .run_mobile_plugin(
                "prepareRelay",
                PrepareRelayRequest {
                    request_json,
                    session_id,
                    generation,
                    prepare_deadline_ms,
                    lease_deadline_ms,
                },
            )
            .map_err(|error| match error {
                PluginInvokeError::InvokeRejected(rejected) => RelayPrepareError::from_reject(
                    rejected.code.as_deref(),
                    rejected.message.unwrap_or_default(),
                ),
                other => RelayPrepareError::Failed {
                    code: None,
                    message: other.to_string(),
                },
            })
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (
            app,
            request_json,
            session_id,
            generation,
            prepare_deadline_ms,
            lease_deadline_ms,
        );
        Err(RelayPrepareError::Unavailable(
            "Relay prepare is only available on Android".to_string(),
        ))
    }
}

/// Stops active or pending relay leases for `session_id` / `lease`; idempotent.
pub fn stop_relay<R: Runtime>(
    app: &AppHandle<R>,
    session_id: Option<String>,
    lease: Option<i64>,
) -> Result<(), String> {
    stop_relay_with_reason(app, session_id, lease, None)
}

/// Stops active or pending relay leases, optionally tagging a typed loss reason (e.g. `withdrawn`).
pub fn stop_relay_with_reason<R: Runtime>(
    app: &AppHandle<R>,
    session_id: Option<String>,
    lease: Option<i64>,
    loss_reason: Option<RelayLossReason>,
) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;
        let loss_reason = loss_reason
            .and_then(|r| serde_json::to_value(r).ok())
            .and_then(|v| v.as_str().map(str::to_string));
        plugin
            .0
            .run_mobile_plugin::<serde_json::Value>(
                "stopRelay",
                StopRelayRequest {
                    session_id,
                    lease,
                    loss_reason,
                },
            )
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, session_id, lease, loss_reason);
        Ok(())
    }
}

/// Queries Kotlin's authoritative relay lease state and optional last loss reason.
pub fn get_relay_status<R: Runtime>(
    app: &AppHandle<R>,
    consume_loss: bool,
) -> Result<RelayStatusReply, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;
        plugin
            .0
            .run_mobile_plugin("getRelayStatus", GetRelayStatusRequest { consume_loss })
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, consume_loss);
        Ok(RelayStatusReply {
            active: false,
            session_id: None,
            lease: None,
            network_epoch: None,
            last_loss_reason: None,
            last_loss_session_id: None,
            last_loss_generation: None,
            last_loss_attempt_id: None,
        })
    }
}

/// Seals sensitive relay discovery JSON using `AndroidKeyStore` (`AES/GCM/NoPadding`).
pub fn seal_relay_secret<R: Runtime>(
    app: &AppHandle<R>,
    plaintext_json: &str,
) -> Result<SealedRelayBlob, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;
        plugin
            .0
            .run_mobile_plugin("sealRelaySecret", SealSecretRequest { plaintext_json })
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, plaintext_json);
        Err("Android Keystore sealing is only available on Android".to_string())
    }
}

/// Unseals sensitive relay discovery JSON via `AndroidKeyStore` (`AES/GCM/NoPadding`).
pub fn unseal_relay_secret<R: Runtime>(
    app: &AppHandle<R>,
    blob: SealedRelayBlob,
) -> Result<String, String> {
    #[cfg(target_os = "android")]
    {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct UnsealReply {
            plaintext_json: String,
        }
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;
        let reply: UnsealReply = plugin
            .0
            .run_mobile_plugin("unsealRelaySecret", blob)
            .map_err(|error| error.to_string())?;
        Ok(reply.plaintext_json)
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, blob);
        Err("Android Keystore unsealing is only available on Android".to_string())
    }
}

pub fn get_vpn_logs<R: Runtime>(
    app: &AppHandle<R>,
    after_id: Option<u64>,
    limit: Option<u32>,
    sources: Option<Vec<LogSource>>,
    levels: Option<Vec<LogLevel>>,
) -> Result<LogTailResponse, String> {
    #[cfg(target_os = "android")]
    {
        let normalized_limit = limit.map(|value| value.clamp(1, ANDROID_VPN_LOG_LIMIT_MAX));
        let normalized_sources = sources.filter(|list| !list.is_empty());
        let normalized_levels = levels.filter(|list| !list.is_empty());
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin(
                "getVpnLogs",
                GetVpnLogsRequest {
                    after_id,
                    limit: normalized_limit,
                    sources: normalized_sources,
                    levels: normalized_levels,
                },
            )
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, after_id, limit, sources, levels);
        Err("Android VPN logs are only available on Android".to_string())
    }
}

/// Kotlin `getVpnMetrics` reply: `{ latest, samples }`.
#[derive(Debug, Clone, Deserialize)]
struct AndroidVpnMetricsReply {
    latest: RuntimeMetricsSnapshot,
    #[serde(default)]
    samples: Vec<AndroidVpnMetricsSample>,
}

#[cfg(target_os = "android")]
fn fetch_vpn_metrics_reply<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<AndroidVpnMetricsReply, String> {
    let plugin = app
        .try_state::<AndroidVpnPlugin<R>>()
        .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

    plugin
        .0
        .run_mobile_plugin("getVpnMetrics", ())
        .map_err(|error| error.to_string())
}

pub fn get_vpn_metrics<R: Runtime>(app: &AppHandle<R>) -> Result<RuntimeMetricsSnapshot, String> {
    #[cfg(target_os = "android")]
    {
        fetch_vpn_metrics_reply(app).map(|reply| reply.latest)
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android VPN metrics are only available on Android".to_string())
    }
}

pub fn get_vpn_metrics_history<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<Vec<AndroidVpnMetricsSample>, String> {
    #[cfg(target_os = "android")]
    {
        fetch_vpn_metrics_reply(app).map(|reply| reply.samples)
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android VPN metrics are only available on Android".to_string())
    }
}

pub fn get_vpn_status<R: Runtime>(app: &AppHandle<R>) -> Result<AndroidVpnStatus, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin("getVpnStatus", ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android VPN status is only available on Android".to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct AndroidXrayVersionResponse {
    version: Option<String>,
}

/// Returns the bundled libXray version from the Android plugin, when available.
pub fn get_android_xray_version<R: Runtime>(app: &AppHandle<R>) -> Result<Option<String>, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidVpnPlugin<R>>()
            .ok_or_else(|| "Android VPN plugin is not initialized".to_string())?;

        let response: AndroidXrayVersionResponse = plugin
            .0
            .run_mobile_plugin("getXrayVersion", ())
            .map_err(|error| error.to_string())?;
        Ok(response.version.filter(|value| !value.trim().is_empty()))
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android Xray version is only available on Android".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::GetVpnLogsRequest;
    use proxy_core::{LogLevel, LogSource};
    use serde_json::json;

    #[test]
    fn get_vpn_logs_request_omits_none_fields() {
        let payload = GetVpnLogsRequest {
            after_id: None,
            limit: None,
            sources: None,
            levels: None,
        };
        let value = serde_json::to_value(payload).expect("serialize request");
        assert_eq!(value, json!({}));
    }

    #[test]
    fn android_vpn_status_defaults_seq_and_session_id() {
        let value = json!({
            "state": "connected",
            "message": null,
            "active_outbound": "proxy",
            "listening": true,
        });
        let status: super::AndroidVpnStatus =
            serde_json::from_value(value).expect("deserialize status without seq");
        assert_eq!(status.seq, 0);
        assert_eq!(status.session_id, None);
        assert_eq!(status.state, super::AndroidVpnState::Connected);
    }

    #[test]
    fn probe_reject_codes_map_to_typed_errors() {
        use super::ProbeCoreError as E;
        assert_eq!(
            E::from_reject(Some(super::PROBE_REJECT_SESSION_ACTIVE), "x".into()),
            E::SessionActive
        );
        assert_eq!(
            E::from_reject(Some(super::PROBE_REJECT_ALREADY_RUNNING), "x".into()),
            E::AlreadyRunning
        );
        assert_eq!(
            E::from_reject(Some(super::PROBE_REJECT_STOP_REQUESTED), "x".into()),
            E::StopRequested
        );
        assert_eq!(
            E::from_reject(None, "boom".into()),
            E::Failed("boom".into())
        );
    }

    #[test]
    fn start_probe_core_request_uses_camel_case() {
        let value = serde_json::to_value(super::StartProbeCoreRequest {
            config_json: "{}".into(),
        })
        .expect("serialize");
        assert_eq!(value, json!({ "configJson": "{}" }));
    }

    #[test]
    fn set_reconnecting_request_roundtrips_the_kotlin_arg_name() {
        // Kotlin `SetReconnectingArgs.reconnecting` parses exactly this key.
        for flag in [true, false] {
            let value = serde_json::to_value(super::SetReconnectingRequest { reconnecting: flag })
                .expect("serialize");
            assert_eq!(value, json!({ "reconnecting": flag }));
        }
    }

    #[test]
    fn android_vpn_status_deserializes_seq_and_session_id() {
        let value = json!({
            "state": "disconnecting",
            "message": "Останавливаем VPN-туннель",
            "active_outbound": "proxy",
            "listening": false,
            "seq": 12,
            "session_id": "7",
        });
        let status: super::AndroidVpnStatus =
            serde_json::from_value(value).expect("deserialize status with seq");
        assert_eq!(status.seq, 12);
        assert_eq!(status.session_id.as_deref(), Some("7"));
        assert_eq!(status.state, super::AndroidVpnState::Disconnecting);
    }

    #[test]
    fn mobile_capability_grants_android_plugin_defaults() {
        let raw = include_str!("../../capabilities/mobile.json");
        let value: serde_json::Value =
            serde_json::from_str(raw).expect("capabilities/mobile.json parses");
        assert_eq!(value["identifier"], "mobile");
        assert_eq!(value["platforms"][0], "android");
        assert_eq!(value["windows"][0], "settings");
        let permissions = value["permissions"].as_array().expect("permissions array");
        let as_str: Vec<&str> = permissions
            .iter()
            .filter_map(|item| item.as_str())
            .collect();
        assert!(as_str.contains(&proxy_core::config::mobile::ANDROID_VPN_PERMISSION_DEFAULT));
        assert!(as_str.contains(&proxy_core::config::mobile::ANDROID_SETTINGS_PERMISSION_DEFAULT));
        assert!(as_str.contains(&"core:event:default"));
    }

    #[test]
    fn get_vpn_logs_request_serializes_present_fields() {
        let payload = GetVpnLogsRequest {
            after_id: Some(10),
            limit: Some(250),
            sources: Some(vec![LogSource::Xray]),
            levels: Some(vec![LogLevel::Warn]),
        };
        let value = serde_json::to_value(payload).expect("serialize request");
        assert_eq!(
            value,
            json!({
                "after_id": 10,
                "limit": 250,
                "sources": ["xray"],
                "levels": ["warn"],
            })
        );
    }

    #[test]
    fn metrics_sample_decodes_process_counters_source() {
        let value = json!({
            "ping_ms": null, "rx_bytes_total": 2000, "tx_bytes_total": 200,
            "rx_bps": 1000, "tx_bps": null, "sampled_at": 1700,
            "source": "process_counters", "stale": false,
            "session_id": "s-1", "seq": 3
        });
        let sample: proxy_core::telemetry::metrics::AndroidVpnMetricsSample =
            serde_json::from_value(value).expect("decode process_counters");
        assert_eq!(sample.source, proxy_core::MetricsSource::ProcessCounters);
        assert_eq!(sample.rx_bps, Some(1000));
    }

    #[test]
    fn metrics_reply_decodes_latest_and_samples_with_nulls() {
        let value = json!({
            "latest": {
                "ping_ms": null, "rx_bytes_total": 20, "tx_bytes_total": 8,
                "rx_bps": 5, "tx_bps": null, "sampled_at": 1700,
                "source": "xray_stats", "stale": false,
                "session_id": "s-1", "seq": 2
            },
            "samples": [
                {
                    "ping_ms": null, "rx_bytes_total": 10, "tx_bytes_total": 4,
                    "rx_bps": null, "tx_bps": null, "sampled_at": 1000,
                    "source": "xray_stats", "stale": false,
                    "session_id": "s-1", "seq": 1
                },
                {
                    "ping_ms": 40, "rx_bytes_total": 20, "tx_bytes_total": 8,
                    "rx_bps": 5, "tx_bps": null, "sampled_at": 1700,
                    "source": "xray_stats", "stale": true,
                    "session_id": "s-1", "seq": 2
                }
            ]
        });
        let reply: super::AndroidVpnMetricsReply =
            serde_json::from_value(value).expect("decode {latest, samples}");
        assert_eq!(reply.latest.rx_bytes_total, 20);
        assert_eq!(reply.samples.len(), 2);
        assert_eq!(reply.samples[0].session_id, "s-1");
        assert_eq!(reply.samples[0].seq, 1);
        assert_eq!(reply.samples[1].seq, 2);
        assert_eq!(reply.samples[1].ping_ms, Some(40));
    }

    #[test]
    fn metrics_reply_decodes_without_samples() {
        let value = json!({
            "latest": {
                "rx_bytes_total": 0, "tx_bytes_total": 0, "sampled_at": 1,
                "source": "unavailable", "stale": true
            }
        });
        let reply: super::AndroidVpnMetricsReply =
            serde_json::from_value(value).expect("decode {latest}");
        assert!(reply.samples.is_empty());
    }

    #[test]
    fn accepts_keystore_reply_and_encodes_unseal_arguments() {
        let reply = json!({
            "format": "android_keystore_aes256gcm_v1",
            "iv_b64": "fixture-iv",
            "ciphertext_b64": "fixture-ciphertext",
        });

        let blob: super::SealedRelayBlob =
            serde_json::from_value(reply).expect("decode Kotlin sealRelaySecret reply");
        let arguments = serde_json::to_value(blob).expect("encode unsealRelaySecret arguments");

        assert_eq!(
            arguments,
            json!({
                "format": "android_keystore_aes256gcm_v1",
                "ivB64": "fixture-iv",
                "ciphertextB64": "fixture-ciphertext",
            })
        );
    }

    #[test]
    fn relay_prepare_request_uses_camel_case_and_error_maps_reject_codes() {
        let req = serde_json::to_value(super::PrepareRelayRequest {
            request_json: "{\"version\":1}".into(),
            session_id: "sess-1".into(),
            generation: 2,
            prepare_deadline_ms: 46_000,
            lease_deadline_ms: 76_000,
        })
        .expect("serialize");
        assert_eq!(
            req,
            json!({
                "requestJson": "{\"version\":1}",
                "sessionId": "sess-1",
                "generation": 2,
                "prepareDeadlineMs": 46_000,
                "leaseDeadlineMs": 76_000,
            })
        );
        assert_eq!(
            super::RelayPrepareError::from_reject(Some("relay_unavailable"), "missing".into()),
            super::RelayPrepareError::Unavailable("missing".into())
        );
        assert_eq!(
            super::RelayPrepareError::from_reject(Some("permission_required"), "perm".into()),
            super::RelayPrepareError::PermissionRequired("perm".into())
        );
        assert_eq!(
            super::RelayPrepareError::from_reject(Some("canceled"), "stop".into()),
            super::RelayPrepareError::Canceled("stop".into())
        );
    }
}
