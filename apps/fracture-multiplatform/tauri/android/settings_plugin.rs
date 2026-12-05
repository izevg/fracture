//! Inline Tauri mobile plugin bridge for Android system settings intents.

#[cfg(target_os = "android")]
use serde::Deserialize;
use serde::Serialize;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

use crate::mobile::AndroidPermissionStatus;

#[cfg(target_os = "android")]
pub(crate) fn get_lan_ipv4<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<Option<std::net::Ipv4Addr>, String> {
    #[derive(Deserialize)]
    struct LanAddress {
        ip: Option<std::net::Ipv4Addr>,
    }
    app.try_state::<AndroidSettingsPlugin<R>>()
        .ok_or_else(|| "Android settings plugin is not initialized".to_owned())?
        .0
        .run_mobile_plugin::<LanAddress>("getLanIpv4", ())
        .map(|address| address.ip)
        .map_err(|error| error.to_string())
}

#[derive(Serialize)]
struct OpenSettingsRequest {
    action: String,
}

pub struct AndroidSettingsPlugin<R: Runtime>(PluginHandle<R>);

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-settings")
        .setup(|app, api| {
            #[cfg(target_os = "android")]
            {
                let handle = api.register_android_plugin(
                    "io.fracture.client.plugin",
                    "AndroidSettingsPlugin",
                )?;
                app.manage(AndroidSettingsPlugin(handle));
            }
            Ok(())
        })
        .build()
}

pub fn get_permission_status<R: Runtime>(
    app: &AppHandle<R>,
) -> Result<AndroidPermissionStatus, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidSettingsPlugin<R>>()
            .ok_or_else(|| "Android settings plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin("getPermissionStatus", ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Android permission status is only available on Android".to_string())
    }
}

pub fn open_settings<R: Runtime>(
    app: &AppHandle<R>,
    action: &str,
) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidSettingsPlugin<R>>()
            .ok_or_else(|| "Android settings plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin::<serde_json::Value>(
                "openSettings",
                OpenSettingsRequest {
                    action: action.to_string(),
                },
            )
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = (app, action);
        Err("Android settings intents are only available on Android".to_string())
    }
}

pub fn get_device_profile<R: Runtime>(app: &AppHandle<R>) -> Result<serde_json::Value, String> {
    #[cfg(target_os = "android")]
    {
        let plugin = app
            .try_state::<AndroidSettingsPlugin<R>>()
            .ok_or_else(|| "Android settings plugin is not initialized".to_string())?;

        plugin
            .0
            .run_mobile_plugin::<serde_json::Value>("getDeviceProfile", ())
            .map_err(|error| error.to_string())
    }

    #[cfg(not(target_os = "android"))]
    {
        let _ = app;
        Err("Device profile is only available on Android".to_string())
    }
}
