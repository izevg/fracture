//! Android VK account login, Android Keystore-sealed token persistence,
//! TURN credential test, and dynamic wire-2 VK relay binding upgrade.

use std::path::{Path, PathBuf};

use proxy_core::relay::{
    BindingV1, ProviderParameters, RelayProvider, VkTurnParameters,
    VK_TURN_CREDENTIALS_WIRE_VERSION,
};
use proxy_core::{VkAuthStatus, VkTurnTestResult};
use relay_auth::{ActiveVkCall, VkCallsClient};
use serde::{Deserialize, Serialize};
use tauri::{path::BaseDirectory, AppHandle, Manager};
use zeroize::Zeroizing;

use crate::android::relay_auth as android_vk;
use crate::mobile::discovery::keystore::{
    AppRelaySecretBox, RelaySecretBox, SealedManifestEnvelope, SEALED_FORMAT_V1,
};

const SEALED_VK_AUTH_REL_PATH: &str = "mobile-foundation/vk-auth.sealed.json";
const REFRESH_MARGIN_SECS: i64 = 60;

#[derive(Clone, Serialize, Deserialize)]
struct StoredMobileVkAccount {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<i64>,
}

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

pub async fn logout_vk(app: &AppHandle) -> Result<VkAuthStatus, String> {
    if let Ok(path) = sealed_vk_path(app) {
        let _ = tokio::fs::remove_file(path).await;
    }
    let _ = android_vk::clear_vk_cookies(app).await;
    Ok(VkAuthStatus::default())
}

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
pub(crate) async fn upgrade_mobile_vk_binding_if_needed(
    app: &AppHandle,
    binding: &BindingV1,
) -> Result<(BindingV1, Option<ActiveVkCall>), String> {
    if binding.provider != RelayProvider::VkTurn {
        return Ok((binding.clone(), None));
    }
    let ProviderParameters::VkTurn(ref params) = binding.parameters else {
        return Ok((binding.clone(), None));
    };
    let now = chrono::Utc::now().timestamp();
    let has_fresh_creds = binding.wire_version == VK_TURN_CREDENTIALS_WIRE_VERSION
        && params
            .turn_credentials
            .as_ref()
            .is_some_and(|creds| creds.expires_at > now.saturating_add(REFRESH_MARGIN_SECS));
    if has_fresh_creds {
        return Ok((binding.clone(), None));
    }
    let Some(account) = load_sealed_account(app).await? else {
        return Err("Сначала авторизуйтесь в сигнальном канале".to_string());
    };

    let client = VkCallsClient::new().map_err(|error| error.to_string())?;
    let (issued, active_call) = client
        .start_and_acquire_turn(&account.access_token)
        .await
        .map_err(|error| error.to_string())?;

    let mut upgraded = binding.clone();
    upgraded.wire_version = VK_TURN_CREDENTIALS_WIRE_VERSION;
    upgraded.parameters = ProviderParameters::VkTurn(Box::new(VkTurnParameters {
        turnable_client: params.turnable_client.clone(),
        turn_credentials: Some(issued.to_relay_credentials(now)),
    }));
    Ok((upgraded, Some(active_call)))
}

pub(crate) async fn finish_vk_call_best_effort(call: ActiveVkCall) {
    if let Ok(client) = VkCallsClient::new() {
        let _ = tokio::time::timeout(std::time::Duration::from_secs(6), call.finish(&client)).await;
    }
}

fn sealed_vk_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .resolve(SEALED_VK_AUTH_REL_PATH, BaseDirectory::AppData)
        .map_err(|error| format!("Не удалось определить путь хранения данных авторизации: {error}"))
}

pub(crate) fn load_sealed_token_at(
    data_dir: &Path,
    secrets: &dyn RelaySecretBox,
) -> Result<Option<Zeroizing<String>>, String> {
    let path = data_dir.join(SEALED_VK_AUTH_REL_PATH);
    Ok(load_sealed_account_from_path(&path, secrets)?
        .map(|account| Zeroizing::new(account.access_token)))
}

fn load_sealed_account_from_path(
    path: &Path,
    secrets: &dyn RelaySecretBox,
) -> Result<Option<StoredMobileVkAccount>, String> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Не удалось прочитать данные авторизации: {error}")),
    };
    let envelope: SealedManifestEnvelope = serde_json::from_slice(&bytes)
        .map_err(|_| "Повреждённый контейнер авторизации".to_string())?;
    if envelope.format != SEALED_FORMAT_V1 {
        return Err("Неподдерживаемый формат контейнера авторизации".to_string());
    }
    let plaintext = Zeroizing::new(secrets.unseal(&envelope)?);
    let account: StoredMobileVkAccount = serde_json::from_str(&plaintext)
        .map_err(|_| "Не удалось декодировать данные авторизации".to_string())?;
    if account.access_token.trim().is_empty() {
        return Ok(None);
    }
    Ok(Some(account))
}

async fn load_sealed_account(app: &AppHandle) -> Result<Option<StoredMobileVkAccount>, String> {
    let path = sealed_vk_path(app)?;
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        load_sealed_account_from_path(&path, &AppRelaySecretBox::new(&app))
    })
    .await
    .map_err(|error| error.to_string())?
}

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
