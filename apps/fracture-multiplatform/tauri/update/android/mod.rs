#[path = "../network.rs"]
mod network;
#[path = "../preferences.rs"]
pub(crate) mod preferences;
#[path = "../release.rs"]
mod release;

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use proxy_core::update::{DesktopUpdate, DesktopUpdateError as Error};
use reqwest::Client;
use semver::Version;
use tauri::{AppHandle, Manager, State};
use tokio::{fs, sync::Semaphore};

use crate::android::update as plugin;
use crate::mobile::unknown_installer_source;

use self::release::{Asset, Package, Release, GITHUB_REPOSITORY};

const PUBLIC_KEY: Option<&str> = option_env!("FRACTURE_UPDATER_PUBLIC_KEY");
const PLAY_STORE: &str = "play_store";
const PLAY_STORE_URL: &str = "https://play.google.com/store/apps/details?id=io.fracture.client";

#[derive(Clone)]
struct Offer {
    release: Release,
    delivery: Delivery,
}

#[derive(Clone)]
enum Delivery {
    PlayStore,
    Sideload(Asset),
}

pub struct UpdateState {
    lease: Semaphore,
    preferences: preferences::Preferences,
    offer: Mutex<Option<Offer>>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            lease: Semaphore::new(1),
            preferences: preferences::Preferences::default(),
            offer: Mutex::new(None),
        }
    }
}

#[tauri::command]
pub async fn check_desktop_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
) -> Result<DesktopUpdate, Error> {
    check(&app, &state, false).await
}

async fn check(app: &AppHandle, state: &UpdateState, stage: bool) -> Result<DesktopUpdate, Error> {
    let _lease = state.lease.try_acquire().map_err(|_| Error::Busy)?;
    let (view, offer) = fetch_offer(app, stage).await?;
    *state.offer.lock().map_err(|_| Error::Busy)? = offer;
    Ok(view)
}

async fn fetch_offer(
    app: &AppHandle,
    stage: bool,
) -> Result<(DesktopUpdate, Option<Offer>), Error> {
    let client = network::client(None)?;
    let Some(latest) = network::latest(&client).await? else {
        return Ok((DesktopUpdate::Unavailable, None));
    };
    let installed = Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo version is SemVer");
    let Some(release) = latest.newer_than(&installed)? else {
        if let Ok(path) = apk_path(app) {
            let _ = fs::remove_file(path).await;
        }
        return Ok((DesktopUpdate::UpToDate, None));
    };
    let installer_source = installer_source(app).await;
    if installer_source == PLAY_STORE {
        let view = release.view(true, false, None, Some(PLAY_STORE));
        return Ok((
            view,
            Some(Offer {
                release,
                delivery: Delivery::PlayStore,
            }),
        ));
    }
    let (Some(public_key), Some(package)) = (
        PUBLIC_KEY.filter(|key| !key.is_empty()),
        Package::for_target("android", std::env::consts::ARCH, "apk"),
    ) else {
        return Ok((
            release.view(false, false, None, Some(&installer_source)),
            None,
        ));
    };
    let Some(manifest) = network::manifest(&client, &release).await? else {
        return Ok((
            release.view(false, false, None, Some(&installer_source)),
            None,
        ));
    };
    let asset = manifest.asset(public_key, release.version(), package)?;
    let path = apk_path(app)?;
    let mut staged = verified(&asset, &path).await?;
    if stage && !staged {
        match download(app, &client, &release, &asset, &path).await {
            Ok(()) => staged = true,
            Err(error) => log::warn!("[fracture] Android update staging failed: {error:?}"),
        }
    }
    let view = release.view(true, staged, Some(&asset), Some(&installer_source));
    Ok((
        view,
        Some(Offer {
            release,
            delivery: Delivery::Sideload(asset),
        }),
    ))
}

#[tauri::command]
pub async fn install_desktop_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    version: String,
) -> Result<(), Error> {
    let _lease = state.lease.acquire().await.map_err(|_| Error::Busy)?;
    let offer = state
        .offer
        .lock()
        .map_err(|_| Error::Busy)?
        .as_ref()
        .filter(|offer| offer.release.version().to_string() == version)
        .cloned()
        .ok_or(Error::ReleaseChanged)?;
    if matches!(&offer.delivery, Delivery::PlayStore) || installer_source(&app).await == PLAY_STORE
    {
        return plugin::open_releases(&app, PLAY_STORE_URL).await;
    }
    let Delivery::Sideload(asset) = offer.delivery else {
        return Err(Error::ReleaseChanged);
    };
    let path = apk_path(&app)?;
    if !verified(&asset, &path).await? {
        download(&app, &network::client(None)?, &offer.release, &asset, &path).await?;
        if !verified(&asset, &path).await? {
            return Err(Error::InvalidAsset);
        }
    } else {
        network::emit_progress(&app, network::progress("verifying", asset.size, asset.size));
    }
    // The WebView provides a version only. The verified file remains in the app's private cache.
    let path = path.to_str().ok_or(Error::InstallFailed)?;
    network::emit_progress(
        &app,
        network::progress("installing", asset.size, asset.size),
    );
    plugin::install(&app, path, &version).await
}

async fn installer_source(app: &AppHandle) -> String {
    let app = app.clone();
    tokio::task::spawn_blocking(move || {
        crate::android::settings_plugin::get_permission_status(&app)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .map(|status| status.installer_source)
    .unwrap_or_else(unknown_installer_source)
}

fn apk_path(app: &AppHandle) -> Result<PathBuf, Error> {
    app.path()
        .app_cache_dir()
        .map(|path| path.join("fracture-update").join("update.apk"))
        .map_err(|_| Error::InstallFailed)
}

async fn verified(asset: &Asset, path: &Path) -> Result<bool, Error> {
    let asset = asset.clone();
    let path = path.to_owned();
    tauri::async_runtime::spawn_blocking(move || asset.verify_file(&path).is_ok())
        .await
        .map_err(|_| Error::InstallFailed)
}

async fn download(
    app: &AppHandle,
    client: &Client,
    release: &Release,
    asset: &Asset,
    path: &Path,
) -> Result<(), Error> {
    let dir = path.parent().ok_or(Error::InstallFailed)?;
    fs::create_dir_all(dir)
        .await
        .map_err(|_| Error::InstallFailed)?;
    let pending = dir.join("download.part");
    if let Err(error) = fs::remove_file(&pending).await {
        if error.kind() != ErrorKind::NotFound {
            return Err(Error::InstallFailed);
        }
    }
    let result = async {
        network::download(client, release, asset, &pending, |event| {
            network::emit_progress(app, event)
        })
        .await?;
        fs::rename(&pending, path)
            .await
            .map_err(|_| Error::InstallFailed)
    }
    .await;
    if result.is_err() {
        let _ = fs::remove_file(pending).await;
    }
    result
}

#[tauri::command]
pub async fn open_desktop_releases(app: AppHandle) -> Result<(), Error> {
    plugin::open_releases(
        &app,
        &format!("https://github.com/{GITHUB_REPOSITORY}/releases"),
    )
    .await
}
