//! Android VK account login, Android Keystore-sealed token persistence,
//! TURN credential test, and dynamic wire-2 VK relay binding upgrade.

use std::future::Future;
use std::path::Path;
#[cfg(mobile)]
use std::path::PathBuf;

use proxy_core::relay::{BindingV1, VkTurnCredentials};
use proxy_core::{IpcErrorKind, ProxyError};
#[cfg(mobile)]
use proxy_core::{VkAuthStatus, VkTurnTestResult};
#[cfg(mobile)]
use relay_auth::{ActiveVkCall, VkCallsClient};
use serde::{Deserialize, Serialize};
#[cfg(mobile)]
use tauri::{path::BaseDirectory, AppHandle, Manager};
use zeroize::Zeroizing;

#[cfg(mobile)]
use crate::android::relay_auth as android_vk;
use crate::mobile::discovery::keystore::SealedManifestEnvelope;
#[cfg(mobile)]
use crate::mobile::discovery::keystore::{AppRelaySecretBox, RelaySecretBox};

pub(crate) const SEALED_VK_AUTH_REL_PATH: &str = "mobile-foundation/vk-auth.sealed.json";

#[derive(Clone, Serialize, Deserialize)]
struct StoredMobileVkAccount {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
}

fn parse_sealed_envelope(bytes: &[u8]) -> Result<SealedManifestEnvelope, ProxyError> {
    let envelope: SealedManifestEnvelope = serde_json::from_slice(bytes).map_err(|_| {
        ProxyError::with_kind(
            IpcErrorKind::Io,
            "vk_auth.corrupted_envelope",
            "Saved relay authorization container is corrupted",
        )
    })?;
    if !envelope.is_valid_format() {
        return Err(ProxyError::with_kind(
            IpcErrorKind::Io,
            "vk_auth.unsupported_envelope",
            "Saved relay authorization container format is unsupported",
        ));
    }
    Ok(envelope)
}

fn decode_sealed_vk_token(plaintext: &str) -> Result<Option<Zeroizing<String>>, ProxyError> {
    let account: StoredMobileVkAccount = serde_json::from_str(plaintext).map_err(|_| {
        ProxyError::with_kind(
            IpcErrorKind::Io,
            "vk_auth.corrupted_record",
            "Could not decode saved relay authorization",
        )
    })?;
    Ok((!account.access_token.trim().is_empty()).then(|| Zeroizing::new(account.access_token)))
}

/// Synchronous conditional sealed-token reader shared with Android recovery
/// (which runs on a JNI thread outside Tokio). Bypasses disk read and unseal
/// when `binding` is not `VkTurn` or already has fresh wire-2 credentials.
pub(crate) fn load_vk_token_if_upgrade_needed_sync<UnsealFn>(
    binding: &BindingV1,
    now: i64,
    data_dir: &Path,
    unseal: UnsealFn,
) -> Option<Zeroizing<String>>
where
    UnsealFn: FnOnce(&SealedManifestEnvelope) -> Result<String, String>,
{
    if !relay_auth::adapter::vk_turn_needs_upgrade(binding, now) {
        return None;
    }
    let bytes = std::fs::read(data_dir.join(SEALED_VK_AUTH_REL_PATH)).ok()?;
    let envelope = parse_sealed_envelope(&bytes).ok()?;
    let plaintext = Zeroizing::new(unseal(&envelope).ok()?);
    decode_sealed_vk_token(&plaintext).ok().flatten()
}

/// Async conditional sealed-account upgrade decision used by initial mobile
/// connect and host tests. Reads the sealed file via `tokio::fs::read`,
/// bypasses disk read and unseal when `binding` already has fresh wire-2
/// credentials at `now`, and fails fast when the saved token is absent or blank.
pub(crate) async fn upgrade_mobile_vk_binding_with<UnsealFn, UnsealFut, IssueFn, IssueFut, R>(
    binding: &BindingV1,
    now: i64,
    sealed_path: &Path,
    unseal: UnsealFn,
    issue: IssueFn,
) -> Result<(BindingV1, Option<R>), ProxyError>
where
    UnsealFn: FnOnce(SealedManifestEnvelope) -> UnsealFut,
    UnsealFut: Future<Output = Result<String, ProxyError>>,
    IssueFn: FnOnce(Zeroizing<String>) -> IssueFut,
    IssueFut: Future<Output = Result<(VkTurnCredentials, R), ProxyError>>,
{
    relay_auth::adapter::prepare_vk_binding_with(
        binding,
        now,
        || async move {
            let bytes = match tokio::fs::read(sealed_path).await {
                Ok(bytes) => bytes,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                Err(error) => {
                    return Err(ProxyError::with_debug(
                        IpcErrorKind::Io,
                        "vk_auth.load_failed",
                        "Could not read saved relay authorization",
                        error.to_string(),
                    ));
                }
            };
            let envelope = parse_sealed_envelope(&bytes)?;
            let plaintext = Zeroizing::new(unseal(envelope).await?);
            decode_sealed_vk_token(&plaintext)
        },
        issue,
    )
    .await
}

#[cfg(mobile)]
pub async fn get_vk_auth_status(app: &AppHandle) -> Result<VkAuthStatus, String> {
    match load_sealed_account(app).await? {
        Some(account) => Ok(VkAuthStatus {
            connected: true,
            user_id: account.user_id,
            expires_at: account.expires_at,
        }),
        None => Ok(VkAuthStatus::default()),
    }
}

#[cfg(mobile)]
pub async fn start_vk_login(app: &AppHandle) -> Result<VkAuthStatus, String> {
    let result = android_vk::start_vk_login(app).await?;
    let token = result.access_token.trim().to_owned();
    if token.is_empty() {
        return Err("Не получен токен доступа".to_string());
    }
    let expires_at = result
        .expires_in
        .filter(|&secs| secs > 0)
        .and_then(|secs| i64::try_from(secs).ok())
        .map(|secs| chrono::Utc::now().timestamp().saturating_add(secs));
    let account = StoredMobileVkAccount {
        access_token: token,
        user_id: result
            .user_id
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty()),
        expires_at,
    };
    save_sealed_account(app, &account).await?;
    Ok(VkAuthStatus {
        connected: true,
        user_id: account.user_id,
        expires_at: account.expires_at,
    })
}

#[cfg(mobile)]
pub async fn complete_vk_login_from_url(
    app: &AppHandle,
    redirect_url: &str,
) -> Result<VkAuthStatus, String> {
    let parsed = super::parse_manual_vk_redirect(redirect_url)?;
    let expires_at = parsed
        .expires_in_secs
        .filter(|&secs| secs > 0)
        .and_then(|secs| i64::try_from(secs).ok())
        .map(|secs| chrono::Utc::now().timestamp().saturating_add(secs));
    let account = StoredMobileVkAccount {
        access_token: parsed.access_token.as_str().to_owned(),
        user_id: parsed.user_id,
        expires_at,
    };
    save_sealed_account(app, &account).await?;
    Ok(VkAuthStatus {
        connected: true,
        user_id: account.user_id,
        expires_at: account.expires_at,
    })
}

#[cfg(mobile)]
pub async fn logout_vk(app: &AppHandle) -> Result<VkAuthStatus, String> {
    if let Ok(path) = sealed_vk_path(app) {
        let _ = tokio::fs::remove_file(path).await;
    }
    let _ = android_vk::clear_vk_cookies(app).await;
    Ok(VkAuthStatus::default())
}

#[cfg(mobile)]
pub async fn test_vk_turn_credentials(app: &AppHandle) -> Result<VkTurnTestResult, String> {
    let account = load_sealed_account(app)
        .await?
        .ok_or_else(|| "Сначала авторизуйтесь в сигнальном канале".to_string())?;
    let client = VkCallsClient::new().map_err(|error| error.to_string())?;
    let issued = client
        .test_turn_credentials(&account.access_token)
        .await
        .map_err(|error| error.to_string())?;
    Ok(VkTurnTestResult {
        server_count: u32::try_from(issued.server_count()).unwrap_or(u32::MAX),
        primary_address: Some(issued.primary_address().to_owned()),
        ttl_secs: issued.ttl_secs(),
    })
}

/// Upgrades a `VkTurn` binding to wire 2 with fresh `ExplicitTURN` credentials
/// from the stored Android Keystore-sealed VK token when needed.
#[cfg(mobile)]
pub(crate) async fn upgrade_mobile_vk_binding_if_needed(
    app: &AppHandle,
    binding: &BindingV1,
) -> Result<(BindingV1, Option<ActiveVkCall>), String> {
    let now = chrono::Utc::now().timestamp();
    let path = sealed_vk_path(app)?;
    let unseal_app = app.clone();
    upgrade_mobile_vk_binding_with(
        binding,
        now,
        &path,
        move |envelope| async move {
            tokio::task::spawn_blocking(move || {
                AppRelaySecretBox::new(&unseal_app).unseal(&envelope)
            })
            .await
            .map_err(|error| {
                ProxyError::with_debug(
                    IpcErrorKind::Io,
                    "vk_auth.unseal_join_failed",
                    "Could not unseal saved relay authorization",
                    error.to_string(),
                )
            })?
            .map_err(|message| ProxyError::new(IpcErrorKind::Io, "vk_auth.unseal_failed", message))
        },
        |token| async move {
            let client = VkCallsClient::new().map_err(relay_auth::map_vk_error)?;
            let (issued, active_call) = client
                .start_and_acquire_turn(token.as_str())
                .await
                .map_err(relay_auth::map_vk_error)?;
            Ok((issued.to_relay_credentials(now), active_call))
        },
    )
    .await
    .map_err(|error| error.user_message)
}

#[cfg(mobile)]
pub(crate) async fn finish_vk_call_best_effort(call: ActiveVkCall) {
    if let Ok(client) = VkCallsClient::new() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(6), call.finish(&client)).await;
    }
}

#[cfg(mobile)]
fn sealed_vk_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(SEALED_VK_AUTH_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Не удалось определить путь хранения данных авторизации: {error}"))
}

#[cfg(mobile)]
fn load_sealed_account_from_path(
    path: &Path,
    secrets: &dyn RelaySecretBox,
) -> Result<Option<StoredMobileVkAccount>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Не удалось прочитать данные авторизации: {error}")),
    };
    let envelope = parse_sealed_envelope(&bytes).map_err(|error| error.user_message)?;
    let plaintext = Zeroizing::new(secrets.unseal(&envelope)?);
    let account: StoredMobileVkAccount = serde_json::from_str(&plaintext)
        .map_err(|_| "Не удалось декодировать данные авторизации".to_string())?;
    if account.access_token.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(account))
}

#[cfg(mobile)]
async fn load_sealed_account(app: &AppHandle) -> Result<Option<StoredMobileVkAccount>, String> {
    let path = sealed_vk_path(app)?;
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        load_sealed_account_from_path(&path, &AppRelaySecretBox::new(&app))
    })
    .await
    .map_err(|error| error.to_string())?
}

#[cfg(mobile)]
async fn save_sealed_account(
    app: &AppHandle,
    account: &StoredMobileVkAccount,
) -> Result<(), String> {
    let path = sealed_vk_path(app)?;
    let plaintext = Zeroizing::new(
        serde_json::to_string(account)
            .map_err(|error| format!("Не удалось сериализовать данные авторизации: {error}"))?,
    );
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        let envelope = AppRelaySecretBox::new(&app).seal(&plaintext)?;
        let raw = serde_json::to_string(&envelope)
            .map_err(|error| format!("Не удалось сериализовать контейнер авторизации: {error}"))?;
        crate::mobile::persistence::atomic_write(&path, &raw)
            .map_err(|error| format!("Не удалось сохранить данные авторизации: {error}"))
    })
    .await
    .map_err(|error| error.to_string())?
}
