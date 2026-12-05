//! Desktop (macOS / Windows / Linux) VK account login via Tauri WebviewWindow.
//!
//! Opens an ephemeral WebviewWindow on `oauth.vk.ru/authorize` (`client_id=7793118`,
//! `response_type=token`, `scope=1073737727`), captures `#access_token=...` from the
//! redirect URL, stores it in `proxy-service` via IPC (plus a private local fallback
//! file for dev runs when the daemon is not running), and closes the window.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use proxy_core::{IpcCommand, IpcResponse, VkAuthStatus, VkTurnTestResult};
use relay_auth::{parse_oauth_redirect, VkCallsClient, VK_DESKTOP_AUTH_URL};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use zeroize::Zeroizing;

use crate::ipc;

const VK_AUTH_WINDOW_LABEL: &str = "vk-auth";
const VK_LOCAL_FILE: &str = "vk-auth.json";
const VK_WEBVIEW_DATA_DIR: &str = "vk-auth-webview";
const VK_WARMUP_URL: &str = "https://vk.com/";
const LOGIN_TIMEOUT: Duration = Duration::from_secs(300);
const URL_POLL_INTERVAL: Duration = Duration::from_millis(250);
const SILENT_WARMUP_DELAY: Duration = Duration::from_secs(2);
const MAX_SILENT_RESTARTS: u8 = 1;

#[derive(Clone, Serialize, Deserialize)]
struct LocalVkAccount {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
}

struct CapturedToken {
    access_token: Zeroizing<String>,
    user_id: Option<String>,
    expires_in_secs: Option<u64>,
}

enum LoginOutcome {
    Token(CapturedToken),
    Error(String),
    Closed,
}

#[cfg(target_os = "macos")]
mod platform_webview {
    pub const USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
        AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.6 Safari/605.1.15";
}

#[cfg(target_os = "windows")]
mod platform_webview {
    pub const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
        AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
mod platform_webview {
    pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64) \
        AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";
}

pub async fn get_vk_auth_status(app: &AppHandle) -> Result<VkAuthStatus, String> {
    if let Ok(responses) = ipc::ipc_call(IpcCommand::GetVkAuthStatus).await {
        if let Ok(status) = ipc::extract_response(&responses, |r| match r {
            IpcResponse::VkAuthStatus { status } => Some(status.clone()),
            _ => None,
        }) {
            if status.connected {
                return Ok(status);
            }
            // If daemon has no token yet but unexpired local file does, hydrate daemon best-effort.
            if let Some(local) = load_local_account(app) {
                let now = chrono::Utc::now().timestamp();
                if local.expires_at.is_some_and(|exp| exp <= now) {
                    clear_local_account(app);
                    return Ok(status);
                }
                let remaining = local
                    .expires_at
                    .map(|exp| exp.saturating_sub(now))
                    .filter(|&secs| secs > 0)
                    .and_then(|secs| u64::try_from(secs).ok());
                if ipc::ipc_call(IpcCommand::SaveVkAuthToken {
                    access_token: local.access_token.clone(),
                    user_id: local.user_id.clone(),
                    expires_in_secs: remaining,
                })
                .await
                .is_ok()
                {
                    clear_local_account(app);
                }
                return Ok(VkAuthStatus {
                    connected: true,
                    user_id: local.user_id,
                    expires_at: local.expires_at,
                });
            }
            return Ok(status);
        }
    }
    let now = chrono::Utc::now().timestamp();
    Ok(load_local_account(app)
        .filter(|local| !local.expires_at.is_some_and(|exp| exp <= now))
        .map(|local| VkAuthStatus {
            connected: true,
            user_id: local.user_id,
            expires_at: local.expires_at,
        })
        .unwrap_or_default())
}

pub async fn start_vk_login(app: &AppHandle) -> Result<VkAuthStatus, String> {
    // Close any stale auth window before starting a fresh login attempt.
    if let Some(existing) = app.get_webview_window(VK_AUTH_WINDOW_LABEL) {
        let _ = existing.close();
        tokio::time::sleep(Duration::from_millis(150)).await;
    }

    let auth_url = tauri::Url::parse(VK_DESKTOP_AUTH_URL)
        .map_err(|_| "Некорректный адрес авторизации".to_string())?;
    let warmup_url = tauri::Url::parse(VK_WARMUP_URL)
        .map_err(|_| "Некорректный адрес подготовки авторизации".to_string())?;

    let outcome_slot: Arc<Mutex<Option<LoginOutcome>>> = Arc::new(Mutex::new(None));
    let nav_slot = Arc::clone(&outcome_slot);
    let close_slot = Arc::clone(&outcome_slot);

    let mut builder = WebviewWindowBuilder::new(
        app,
        VK_AUTH_WINDOW_LABEL,
        WebviewUrl::External(auth_url.clone()),
    )
    .title("Авторизация сигнального канала — Fracture")
    .inner_size(520.0, 720.0)
    .resizable(true)
    .center()
    .user_agent(platform_webview::USER_AGENT)
    .on_navigation(move |url| {
        log_redacted_navigation("nav", url);
        try_record_url(&nav_slot, url.as_str());
        true
    });

    if let Ok(data_dir) = webview_data_dir(app) {
        let _ = std::fs::create_dir_all(&data_dir);
        builder = builder.data_directory(data_dir);
    }

    let window = builder
        .build()
        .map_err(|error| format!("Не удалось открыть окно авторизации: {error}"))?;

    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Destroyed | WindowEvent::CloseRequested { .. }
        ) {
            let mut guard = close_slot.lock().unwrap_or_else(|e| e.into_inner());
            if guard.is_none() {
                *guard = Some(LoginOutcome::Closed);
            }
        }
    });

    let deadline = Instant::now() + LOGIN_TIMEOUT;
    let mut silent_restarts: u8 = 0;
    let mut last_logged_url = String::new();
    let outcome = loop {
        if let Ok(current_url) = window.url() {
            let redacted = redact_url(&current_url);
            if redacted != last_logged_url {
                eprintln!("[fracture:relay-auth] poll {redacted}");
                last_logged_url = redacted;
            }
            if try_record_url(&outcome_slot, current_url.as_str()) {
                // Silent-token warm-up (matches focsq): visit vk.com to establish session
                // cookies, then re-open oauth.vk.ru/authorize to receive #access_token.
                if silent_restarts < MAX_SILENT_RESTARTS {
                    silent_restarts += 1;
                    eprintln!(
                        "[fracture:relay-auth] silent_token detected; warm-up pass {silent_restarts}/{MAX_SILENT_RESTARTS}"
                    );
                    let _ = window.navigate(warmup_url.clone());
                    tokio::time::sleep(SILENT_WARMUP_DELAY).await;
                    let _ = window.navigate(auth_url.clone());
                    tokio::time::sleep(Duration::from_millis(800)).await;
                } else {
                    let mut guard = outcome_slot.lock().unwrap_or_else(|e| e.into_inner());
                    if guard.is_none() {
                        *guard = Some(LoginOutcome::Error(
                            "Не получен токен доступа. Повторите вход.".to_string(),
                        ));
                    }
                }
            }
        }
        if let Some(done) = outcome_slot
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
        {
            break done;
        }
        if Instant::now() >= deadline {
            break LoginOutcome::Error("Время ожидания авторизации истекло (5 минут)".to_string());
        }
        tokio::time::sleep(URL_POLL_INTERVAL).await;
    };

    let _ = window.close();

    match outcome {
        LoginOutcome::Token(captured) => persist_captured_token(app, captured).await,
        LoginOutcome::Error(message) => Err(message),
        LoginOutcome::Closed => Err("Окно входа закрыто до завершения авторизации".to_string()),
    }
}

pub fn open_vk_auth_in_browser() -> Result<String, String> {
    open::that_detached(VK_DESKTOP_AUTH_URL)
        .map_err(|error| format!("Не удалось открыть браузер для авторизации: {error}"))?;
    Ok(VK_DESKTOP_AUTH_URL.to_owned())
}

pub async fn complete_vk_login_from_url(
    app: &AppHandle,
    redirect_url: &str,
) -> Result<VkAuthStatus, String> {
    let parsed = super::parse_manual_vk_redirect(redirect_url)?;
    persist_captured_token(
        app,
        CapturedToken {
            access_token: parsed.access_token,
            user_id: parsed.user_id,
            expires_in_secs: parsed.expires_in_secs,
        },
    )
    .await
}

async fn persist_captured_token(
    app: &AppHandle,
    captured: CapturedToken,
) -> Result<VkAuthStatus, String> {
    if let Ok(responses) = ipc::ipc_call(IpcCommand::SaveVkAuthToken {
        access_token: captured.access_token.as_str().to_owned(),
        user_id: captured.user_id.clone(),
        expires_in_secs: captured.expires_in_secs,
    })
    .await
    {
        if let Ok(status) = ipc::extract_response(&responses, |r| match r {
            IpcResponse::VkAuthStatus { status } => Some(status.clone()),
            _ => None,
        }) {
            clear_local_account(app);
            return Ok(status);
        }
    }
    // Fallback local storage only when daemon IPC is unavailable (e.g. standalone tauri dev).
    save_local_account(app, &captured)?;
    let expires_at = captured
        .expires_in_secs
        .filter(|&secs| secs > 0)
        .and_then(|secs| i64::try_from(secs).ok())
        .map(|secs| chrono::Utc::now().timestamp().saturating_add(secs));
    Ok(VkAuthStatus {
        connected: true,
        user_id: captured.user_id,
        expires_at,
    })
}

pub async fn logout_vk(app: &AppHandle) -> Result<VkAuthStatus, String> {
    clear_local_account(app);
    if let Ok(dir) = app.path().app_local_data_dir() {
        let webview_dir = dir.join("vk-auth-webview");
        let _ = tokio::fs::remove_dir_all(webview_dir).await;
    }
    if let Ok(responses) = ipc::ipc_call(IpcCommand::ClearVkAuthToken).await {
        if let Ok(status) = ipc::extract_response(&responses, |r| match r {
            IpcResponse::VkAuthStatus { status } => Some(status.clone()),
            _ => None,
        }) {
            clear_local_account(app);
            return Ok(status);
        }
    }
    Ok(VkAuthStatus::default())
}

pub async fn test_vk_turn_credentials(app: &AppHandle) -> Result<VkTurnTestResult, String> {
    if let Ok(responses) = ipc::ipc_call(IpcCommand::TestVkTurnCredentials).await {
        match ipc::extract_response(&responses, |r| match r {
            IpcResponse::VkTurnTest { result } => Some(result.clone()),
            _ => None,
        }) {
            Ok(result) => return Ok(result),
            Err(error) => {
                // Only fall back to local execution when the daemon is unavailable/older.
                if !matches!(error, ipc::TrayError::Ipc(_)) {
                    return Err(error.into_message());
                }
            }
        }
    }

    let local = load_local_account(app)
        .ok_or_else(|| "Сначала авторизуйтесь в сигнальном канале".to_string())?;
    let client = VkCallsClient::new().map_err(|error| error.to_string())?;
    let issued = client
        .test_turn_credentials(&local.access_token)
        .await
        .map_err(|error| error.to_string())?;
    Ok(VkTurnTestResult {
        server_count: u32::try_from(issued.server_count()).unwrap_or(u32::MAX),
        primary_address: Some(issued.primary_address().to_owned()),
        ttl_secs: issued.ttl_secs(),
    })
}

/// Records a terminal token/error outcome if present. Returns `true` when VK
/// returned a `silent_token` redirect that needs a `vk.com` warm-up pass.
fn try_record_url(slot: &Arc<Mutex<Option<LoginOutcome>>>, raw_url: &str) -> bool {
    let Some(capture) = parse_oauth_redirect(raw_url) else {
        return false;
    };
    if let Some(token) = capture.access_token {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(LoginOutcome::Token(CapturedToken {
                access_token: token,
                user_id: capture.user_id,
                expires_in_secs: capture.expires_in_secs,
            }));
        }
        return false;
    }
    if capture.path.ends_with("/blank.html") && capture.error.is_some() {
        let mut guard = slot.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(LoginOutcome::Error("Авторизация отклонена".to_string()));
        }
        return false;
    }
    capture.is_silent_token
}

fn redact_url(url: &tauri::Url) -> String {
    let host = url.host_str().unwrap_or("<no-host>");
    let path = url.path();
    let has_query = url.query().is_some();
    let has_fragment = url.fragment().is_some();
    format!("{host}{path} (query={has_query}, fragment={has_fragment})")
}

fn log_redacted_navigation(stage: &str, url: &tauri::Url) {
    eprintln!("[fracture:relay-auth] {stage} {}", redact_url(url));
}

fn webview_data_dir(app: &AppHandle) -> Result<PathBuf, String> {
    if let Ok(state_dir) = std::env::var("FRACTURE_STATE_DIR") {
        let trimmed = state_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed).join(VK_WEBVIEW_DATA_DIR));
        }
    }
    app.path()
        .app_config_dir()
        .map(|dir| dir.join(VK_WEBVIEW_DATA_DIR))
        .map_err(|error| format!("Не удалось определить папку WebView: {error}"))
}

fn local_account_path(app: &AppHandle) -> Result<PathBuf, String> {
    if let Ok(state_dir) = std::env::var("FRACTURE_STATE_DIR") {
        let trimmed = state_dir.trim();
        if !trimmed.is_empty() {
            return Ok(PathBuf::from(trimmed).join(VK_LOCAL_FILE));
        }
    }
    app.path()
        .app_config_dir()
        .map(|dir| dir.join(VK_LOCAL_FILE))
        .map_err(|error| format!("Не удалось определить папку настроек: {error}"))
}

fn load_local_account(app: &AppHandle) -> Option<LocalVkAccount> {
    let path = local_account_path(app).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let account: LocalVkAccount = serde_json::from_slice(&bytes).ok()?;
    (!account.access_token.trim().is_empty()).then_some(account)
}

fn save_local_account(app: &AppHandle, captured: &CapturedToken) -> Result<(), String> {
    let path = local_account_path(app)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("Не удалось создать папку настроек: {error}"))?;
    }
    let expires_at = captured
        .expires_in_secs
        .filter(|&secs| secs > 0)
        .and_then(|secs| i64::try_from(secs).ok())
        .map(|secs| chrono::Utc::now().timestamp().saturating_add(secs));
    let account = LocalVkAccount {
        access_token: captured.access_token.as_str().to_owned(),
        user_id: captured.user_id.clone(),
        expires_at,
    };
    let payload =
        Zeroizing::new(serde_json::to_vec(&account).map_err(|error| {
            format!("Не удалось сериализовать токен сигнального канала: {error}")
        })?);
    let tmp = path.with_extension("json.tmp");
    write_private(&tmp, &payload)?;
    std::fs::rename(&tmp, &path).map_err(|error| {
        let _ = std::fs::remove_file(&tmp);
        format!("Не удалось сохранить токен сигнального канала: {error}")
    })
}

fn clear_local_account(app: &AppHandle) {
    if let Ok(path) = local_account_path(app) {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .map_err(|error| format!("Не удалось записать файл токена сигнального канала: {error}"))?;
    file.write_all(bytes)
        .map_err(|error| format!("Не удалось записать файл токена сигнального канала: {error}"))?;
    let _ = file.sync_all();
    Ok(())
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    std::fs::write(path, bytes)
        .map_err(|error| format!("Не удалось записать файл токена сигнального канала: {error}"))
}
