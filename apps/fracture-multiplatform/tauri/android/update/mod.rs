use proxy_core::update::DesktopUpdateError as Error;
use serde::{Deserialize, Serialize};
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{AppHandle, Manager, Runtime};

struct AndroidUpdatePlugin<R: Runtime>(PluginHandle<R>);

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum Outcome {
    Submitted,
    Opened,
    PermissionRequired,
    DisconnectFailed,
    InvalidAsset,
    Busy,
    Failed,
}

#[derive(Serialize)]
struct Install<'a> {
    path: &'a str,
    version: &'a str,
}

#[derive(Serialize)]
struct OpenReleases<'a> {
    url: &'a str,
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("android-update")
        .setup(|app, api| {
            let handle = api.register_android_plugin(
                "io.fracture.client.plugin.update",
                "AndroidUpdatePlugin",
            )?;
            app.manage(AndroidUpdatePlugin(handle));
            Ok(())
        })
        .build()
}

pub(crate) async fn install(app: &AppHandle, path: &str, version: &str) -> Result<(), Error> {
    match call(app, "installUpdate", Install { path, version }).await? {
        Outcome::Submitted => Ok(()),
        Outcome::PermissionRequired => Err(Error::PermissionRequired),
        Outcome::DisconnectFailed => Err(Error::DisconnectFailed),
        Outcome::InvalidAsset => Err(Error::InvalidAsset),
        Outcome::Busy => Err(Error::Busy),
        Outcome::Opened | Outcome::Failed => Err(Error::InstallFailed),
    }
}

pub(crate) async fn open_releases(app: &AppHandle, url: &str) -> Result<(), Error> {
    match call(app, "openReleases", OpenReleases { url }).await? {
        Outcome::Opened => Ok(()),
        _ => Err(Error::InstallFailed),
    }
}

async fn call(app: &AppHandle, command: &str, args: impl Serialize) -> Result<Outcome, Error> {
    let plugin = app
        .try_state::<AndroidUpdatePlugin<tauri::Wry>>()
        .ok_or(Error::InstallFailed)?;
    plugin
        .0
        .run_mobile_plugin_async(command, args)
        .await
        .map_err(|error| {
            log::warn!("[fracture] Android updater bridge failed: {error}");
            Error::InstallFailed
        })
}
