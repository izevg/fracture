//! Rust bridge to the Android Kotlin `AndroidRelayAuthPlugin` (WebView VK OAuth).

use relay_auth::{VK_MOBILE_AUTH_URL, VK_MOBILE_LOGIN_URL};
use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

struct AndroidRelayAuthPlugin<R: Runtime>(PluginHandle<R>);

#[derive(Deserialize)]
pub(crate) struct VkLoginPluginResult {
    pub access_token: String,
    #[serde(default)]
    pub user_id: Option<String>,
    #[serde(default)]
    pub expires_in: Option<u64>,
}

#[derive(Serialize)]
struct EmptyArgs {}

#[derive(Serialize)]
struct LoginArgs {
    login_url: &'static str,
    oauth_url: &'static str,
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-vk-auth")
        .setup(|app, api| {
            let handle = api.register_android_plugin(
                "io.fracture.client.plugin.relayauth",
                "AndroidRelayAuthPlugin",
            )?;
            app.manage(AndroidRelayAuthPlugin(handle));
            Ok(())
        })
        .build()
}

pub(crate) async fn start_vk_login(app: &AppHandle) -> Result<VkLoginPluginResult, String> {
    let plugin = app
        .try_state::<AndroidRelayAuthPlugin<tauri::Wry>>()
        .ok_or_else(|| "Плагин авторизации недоступен".to_string())?;
    plugin
        .0
        .run_mobile_plugin_async(
            "startVkLogin",
            LoginArgs {
                login_url: VK_MOBILE_LOGIN_URL,
                oauth_url: VK_MOBILE_AUTH_URL,
            },
        )
        .await
        .map_err(|error| format!("Ошибка авторизации: {error}"))
}

pub(crate) async fn clear_vk_cookies(app: &AppHandle) -> Result<(), String> {
    let Some(plugin) = app.try_state::<AndroidRelayAuthPlugin<tauri::Wry>>() else {
        return Ok(());
    };
    let _: serde_json::Value = plugin
        .0
        .run_mobile_plugin_async("clearVkCookies", EmptyArgs {})
        .await
        .map_err(|error| format!("Не удалось удалить файлы cookie авторизации: {error}"))?;
    Ok(())
}
