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

use self::release::{Asset, Package, Release, GITHUB_REPOSITORY};

const PUBLIC_KEY: Option<&str> = option_env!("FRACTURE_UPDATER_PUBLIC_KEY");

#[derive(Clone)]
struct Offer {
    release: Release,
    asset: Asset,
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
    let (Some(public_key), Some(package)) = (
        PUBLIC_KEY.filter(|key| !key.is_empty()),
        Package::for_target("android", std::env::consts::ARCH, "apk"),
    ) else {
        return Ok((release.view(false, false), None));
    };
    let Some(manifest) = network::manifest(&client, &release).await? else {
        return Ok((release.view(false, false), None));
    };
    let asset = manifest.asset(public_key, release.version(), package)?;
    let offer = Offer { release, asset };
    let path = apk_path(app)?;
    let mut staged = verified(&offer.asset, &path).await?;
    if stage && !staged {
        match download(&client, &offer, &path).await {
            Ok(()) => staged = true,
            Err(error) => log::warn!("[fracture] Android update staging failed: {error:?}"),
        }
    }
    Ok((offer.release.view(true, staged), Some(offer)))
}

#[tauri::command]
pub async fn install_desktop_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    version: String,
) -> Result<(), Error> {
    let _lease = state.lease.try_acquire().map_err(|_| Error::Busy)?;
    let offer = state
        .offer
        .lock()
        .map_err(|_| Error::Busy)?
        .as_ref()
        .filter(|offer| offer.release.version().to_string() == version)
        .cloned()
        .ok_or(Error::ReleaseChanged)?;
    let path = apk_path(&app)?;
    if !verified(&offer.asset, &path).await? {
        download(&network::client(None)?, &offer, &path).await?;
        if !verified(&offer.asset, &path).await? {
            return Err(Error::InvalidAsset);
        }
    }
    // The WebView provides a version only. The verified file remains in the app's private cache.
    let path = path.to_str().ok_or(Error::InstallFailed)?;
    plugin::install(&app, path, &version).await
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

async fn download(client: &Client, offer: &Offer, path: &Path) -> Result<(), Error> {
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
        network::download(client, &offer.release, &offer.asset, &pending).await?;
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
