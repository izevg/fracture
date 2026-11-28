mod install;
mod network;
pub(crate) mod preferences;
mod release;

use std::sync::Mutex;

use tempfile::TempDir;

use proxy_core::update::{DesktopUpdate, DesktopUpdateError as Error};
use semver::Version;
use tauri::{AppHandle, State};
use tokio::sync::Semaphore;

use self::release::{Asset, Package, Release, SignedManifest, GITHUB_REPOSITORY};

const PUBLIC_KEY: Option<&str> = option_env!("FRACTURE_UPDATER_PUBLIC_KEY");

struct Offer {
    release: Release,
    manifest: SignedManifest,
    asset: Asset,
    installation: install::Installation,
    staged_download: Option<TempDir>,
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

fn installed_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version is SemVer")
}

#[tauri::command]
pub async fn check_desktop_update(state: State<'_, UpdateState>) -> Result<DesktopUpdate, Error> {
    check(&state).await
}

async fn check(state: &UpdateState) -> Result<DesktopUpdate, Error> {
    let _lease = state.lease.try_acquire().map_err(|_| Error::Busy)?;
    let (view, next) = fetch_offer().await?;
    let previous = {
        let mut current = state.offer.lock().map_err(|_| Error::Busy)?;
        let mut previous = current.take();
        *current = next.map(|mut offer| {
            if let Some(old) = previous.as_mut() {
                if offer.asset == old.asset && offer.installation == old.installation {
                    offer.staged_download = old.staged_download.take();
                }
            }
            offer
        });
        previous
    };
    // A stale download may hold a large temporary package.
    tauri::async_runtime::spawn_blocking(move || drop(previous));
    Ok(view)
}

async fn fetch_offer() -> Result<(DesktopUpdate, Option<Offer>), Error> {
    let client = network::client()?;
    let Some(latest) = network::latest(&client).await? else {
        return Ok((DesktopUpdate::Unavailable, None));
    };
    let Some(release) = latest.newer_than(&installed_version())? else {
        return Ok((DesktopUpdate::UpToDate, None));
    };

    let installation = tauri::async_runtime::spawn_blocking(install::detect)
        .await
        .map_err(|_| Error::InstallFailed)?;
    let (Some(public_key), Some(installation)) =
        (PUBLIC_KEY.filter(|key| !key.is_empty()), installation)
    else {
        return Ok((release.view(false), None));
    };
    let Some(manifest) = network::manifest(&client, &release).await? else {
        return Ok((release.view(false), None));
    };
    let asset = manifest.asset(public_key, release.version(), installation.package())?;
    let view = release.view(true);
    Ok((
        view,
        Some(Offer {
            release,
            manifest,
            asset,
            installation,
            staged_download: None,
        }),
    ))
}

#[tauri::command]
pub async fn install_desktop_update(
    app: AppHandle,
    state: State<'_, UpdateState>,
    version: String,
) -> Result<(), Error> {
    let _lease = state.lease.try_acquire().map_err(|_| Error::Busy)?;
    let mut offer = {
        let mut current = state.offer.lock().map_err(|_| Error::Busy)?;
        let offer = current.as_ref().ok_or(Error::ReleaseChanged)?;
        if version != offer.release.version().to_string() {
            return Err(Error::ReleaseChanged);
        }
        current.take().ok_or(Error::ReleaseChanged)?
    };

    match install_offer(&mut offer).await {
        Ok(()) => {
            app.exit(0);
            Ok(())
        }
        Err(error) => {
            *state.offer.lock().map_err(|_| Error::Busy)? = Some(offer);
            Err(error)
        }
    }
}

async fn install_offer(offer: &mut Offer) -> Result<(), Error> {
    // Keep the verified payload in private storage. The command accepts only the displayed
    // version and never takes a path, URL or launch arguments from the WebView.
    if offer.staged_download.is_none() {
        let dir = tauri::async_runtime::spawn_blocking(|| {
            tempfile::Builder::new()
                .prefix("fracture-update-")
                .tempdir()
        })
        .await
        .map_err(|_| Error::InstallFailed)?
        .map_err(|_| Error::InstallFailed)?;
        let path = dir.path().join(&offer.asset.name);
        network::download(&network::client()?, &offer.release, &offer.asset, &path).await?;
        offer.staged_download = Some(dir);
    }
    // GitHub may only be reachable through the active connection. Downloading never
    // disables it. The verified download survives a failed readiness check for retry.
    require_ready(offer.installation.package(), offer.release.version()).await?;

    let dir = offer.staged_download.take().ok_or(Error::InstallFailed)?;
    let asset = offer.asset.clone();
    let manifest = offer.manifest.clone();
    let installation = offer.installation.clone();
    let version = offer.release.version().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let path = dir.path().join(&asset.name);
        asset.verify_file(&path)?;
        install::apply(&installation, dir, &path, &manifest, &version)
    })
    .await
    .map_err(|_| Error::InstallFailed)?
}

async fn require_ready(package: Package, version: &Version) -> Result<(), Error> {
    let status = crate::commands::get_status()
        .await
        .map_err(|_| Error::DisconnectFirst)?;
    let snapshot = status.snapshot;
    if snapshot.engine.running
        || snapshot.proxy.enabled
        || snapshot.proxy.user_proxy_enabled
        || snapshot.proxy.winhttp_enabled
        || snapshot
            .tunnel
            .is_some_and(|tunnel| tunnel.routes_applied || tunnel.dns_overridden)
        || snapshot.connect_method.is_some()
    {
        return Err(Error::DisconnectFirst);
    }
    if package == Package::LinuxAppImage
        && !snapshot.service.build.is_some_and(|build| {
            Version::parse(&build.version).is_ok_and(|service| service == *version)
        })
    {
        return Err(Error::ServiceUpdateRequired);
    }
    Ok(())
}

#[tauri::command]
pub async fn open_desktop_releases() -> Result<(), Error> {
    tauri::async_runtime::spawn_blocking(|| {
        open::that_detached(format!("https://github.com/{GITHUB_REPOSITORY}/releases"))
    })
    .await
    .map_err(|_| Error::InstallFailed)?
    .map_err(|_| Error::InstallFailed)
}

#[cfg(target_os = "linux")]
pub fn maybe_run_package_helper() -> Option<i32> {
    install::maybe_run_package_helper()
}
