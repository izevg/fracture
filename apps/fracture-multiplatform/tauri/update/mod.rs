mod install;
mod network;
pub(crate) mod preferences;
mod release;
#[cfg(test)]
mod tests;

use std::io::ErrorKind;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use proxy_core::update::{DesktopUpdate, DesktopUpdateError as Error};
use proxy_core::{ConnectionMode, IpcCommand, IpcResponse, StatusSnapshot};
use proxy_ipc::{IpcClient, IpcError};
use semver::Version;
use tauri::{AppHandle, Manager, State};
use tempfile::TempDir;
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use self::release::{Asset, Package, Release, SignedManifest, GITHUB_REPOSITORY};
use crate::ipc::extract_response;

const PUBLIC_KEY: Option<&str> = option_env!("FRACTURE_UPDATER_PUBLIC_KEY");
const RESUME_FILENAME: &str = "resume-connection-after-desktop-update";

struct Offer {
    release: Release,
    manifest: SignedManifest,
    asset: Asset,
    installation: install::Installation,
    staged_download: Option<TempDir>,
}

impl Offer {
    fn view(&self) -> DesktopUpdate {
        self.release.view(
            true,
            self.staged_download.is_some(),
            Some(&self.asset),
            None,
        )
    }

    async fn stage(&mut self, app: &AppHandle, client: &reqwest::Client) -> Result<(), Error> {
        if self.staged_download.is_some() {
            return Ok(());
        }

        let dir = tauri::async_runtime::spawn_blocking(|| {
            tempfile::Builder::new()
                .prefix("fracture-update-")
                .tempdir()
        })
        .await
        .map_err(|_| Error::InstallFailed)?
        .map_err(|_| Error::InstallFailed)?;
        let path = dir.path().join(&self.asset.name);
        let result = network::download(client, &self.release, &self.asset, &path, |event| {
            network::emit_progress(app, event);
        })
        .await;
        if let Err(error) = result {
            tauri::async_runtime::spawn_blocking(move || drop(dir));
            return Err(error);
        }
        self.staged_download = Some(dir);
        Ok(())
    }

    async fn verify_staged(&mut self) -> Result<(), Error> {
        let dir = self.staged_download.take().ok_or(Error::InvalidAsset)?;
        let asset = self.asset.clone();
        let installation = self.installation.clone();
        let version = self.release.version().clone();
        let (dir, result) = tauri::async_runtime::spawn_blocking(move || {
            let path = dir.path().join(&asset.name);
            let result = asset
                .verify_file(&path)
                .and_then(|()| install::check_target(&installation))
                .and_then(|()| install::check_package(&path, &version));
            (dir, result)
        })
        .await
        .map_err(|_| Error::InstallFailed)?;
        if result == Err(Error::InvalidAsset) {
            tauri::async_runtime::spawn_blocking(move || drop(dir));
        } else {
            self.staged_download = Some(dir);
        }
        result
    }

    async fn apply(&mut self) -> Result<(), Error> {
        let dir = self.staged_download.take().ok_or(Error::InstallFailed)?;
        let path = dir.path().join(&self.asset.name);
        let manifest = self.manifest.clone();
        let installation = self.installation.clone();
        let version = self.release.version().clone();
        let asset = self.asset.clone();
        let (staged, result) = tauri::async_runtime::spawn_blocking(move || {
            let result = asset.verify_file(&path).and_then(|()| {
                install::apply(&installation, &dir, &path, &manifest, &version, &asset)
            });
            match result {
                Ok(install::Download::Keep) => {
                    let _ = dir.keep();
                    (None, Ok(()))
                }
                Ok(install::Download::Remove) => {
                    drop(dir);
                    (None, Ok(()))
                }
                Err(Error::InvalidAsset) => (None, Err(Error::InvalidAsset)),
                Err(error) => (Some(dir), Err(error)),
            }
        })
        .await
        .map_err(|_| Error::InstallFailed)?;
        self.staged_download = staged;
        result
    }
}

pub struct UpdateState {
    lease: Semaphore,
    connection: Arc<Semaphore>,
    preferences: preferences::Preferences,
    offer: Mutex<Option<Offer>>,
}

impl Default for UpdateState {
    fn default() -> Self {
        Self {
            lease: Semaphore::new(1),
            connection: Arc::new(Semaphore::new(1)),
            preferences: preferences::Preferences::default(),
            offer: Mutex::new(None),
        }
    }
}

pub(crate) fn connection_lease(app: &AppHandle) -> Result<OwnedSemaphorePermit, Error> {
    app.state::<UpdateState>()
        .connection
        .clone()
        .try_acquire_owned()
        .map_err(|_| Error::Busy)
}

fn installed_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo package version is SemVer")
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
    let client = release_client().await?;
    let (view, mut next) = fetch_offer(&client).await?;
    let mut previous = state.offer.lock().map_err(|_| Error::Busy)?.take();
    if let (Some(offer), Some(old)) = (next.as_mut(), previous.as_mut()) {
        if offer.asset == old.asset && offer.installation == old.installation {
            offer.staged_download = old.staged_download.take();
        }
    }
    // A stale download may hold a large temporary package.
    tauri::async_runtime::spawn_blocking(move || drop(previous));
    if stage {
        if let Some(offer) = next.as_mut() {
            if let Err(error) = offer.stage(app, &client).await {
                log::warn!("[fracture] desktop update could not be staged: {error:?}");
            }
        }
    }
    let view = next.as_ref().map(Offer::view).unwrap_or(view);
    *state.offer.lock().map_err(|_| Error::Busy)? = next;
    Ok(view)
}

async fn fetch_offer(client: &reqwest::Client) -> Result<(DesktopUpdate, Option<Offer>), Error> {
    let Some(latest) = network::latest(client).await? else {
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
        log::debug!("[fracture] no supported updater key or desktop installation");
        return Ok((release.view(false, false, None, None), None));
    };
    let Some(manifest) = network::manifest(client, &release).await? else {
        return Ok((release.view(false, false, None, None), None));
    };
    let asset = manifest.asset(public_key, release.version(), installation.package())?;
    let view = release.view(true, false, Some(&asset), None);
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
    // A click during automatic staging can reuse the result of that download.
    let _lease = state.lease.acquire().await.map_err(|_| Error::Busy)?;
    let mut offer = {
        let mut current = state.offer.lock().map_err(|_| Error::Busy)?;
        let offer = current.as_ref().ok_or(Error::ReleaseChanged)?;
        if version != offer.release.version().to_string() {
            return Err(Error::ReleaseChanged);
        }
        current.take().ok_or(Error::ReleaseChanged)?
    };

    match install_offer(&app, &mut offer).await {
        Ok(_connection) => {
            state.connection.close();
            app.exit(0);
            Ok(())
        }
        Err(error) => {
            *state.offer.lock().map_err(|_| Error::Busy)? = Some(offer);
            Err(error)
        }
    }
}

async fn install_offer(app: &AppHandle, offer: &mut Offer) -> Result<OwnedSemaphorePermit, Error> {
    if offer.staged_download.is_none() {
        offer.stage(app, &release_client().await?).await?;
    } else {
        network::emit_progress(
            app,
            network::progress("verifying", offer.asset.size, offer.asset.size),
        );
    }
    // The caller only chooses the offered version. No path, URL, or installer flags
    // cross the WebView boundary. Verify the exact cached bytes before changing the connection.
    offer.verify_staged().await?;

    let connection = connection_lease(app)?;
    let snapshot = service_snapshot().await?;
    if offer.installation.package() == Package::LinuxAppImage
        && !snapshot
            .as_ref()
            .and_then(|snapshot| snapshot.service.build.as_ref())
            .is_some_and(|build| {
                appimage_service_compatible(&build.version, offer.release.version())
            })
    {
        return Err(Error::ServiceUpdateRequired);
    }

    let active = snapshot.as_ref().is_some_and(has_connection_state);
    let resume = snapshot.as_ref().is_some_and(is_connected);
    if resume {
        write_resume_flag(app, true).await?;
    }
    let result = async {
        if active {
            crate::commands::disable_proxy_with_existing_lease()
                .await
                .map_err(|error| {
                    log::warn!("[fracture] could not disconnect for update: {error}");
                    Error::DisconnectFailed
                })?;
            let stopped = service_snapshot()
                .await?
                .is_some_and(|snapshot| !has_connection_state(&snapshot));
            if !stopped {
                return Err(Error::DisconnectFailed);
            }
        }
        network::emit_progress(
            app,
            network::progress("installing", offer.asset.size, offer.asset.size),
        );
        offer.apply().await
    }
    .await;

    if result.is_err() && resume {
        let snapshot = service_snapshot().await.ok().flatten();
        resume_connection(app, snapshot.as_ref()).await;
    }
    result.map(|()| connection)
}

async fn release_client() -> Result<reqwest::Client, Error> {
    let snapshot = service_snapshot().await.ok().flatten();
    let port = snapshot.as_ref().and_then(local_proxy_port);
    network::client(port)
}

/// The raw service snapshot represents state owned by Fracture. The UI snapshot
/// can also report arbitrary Windows user proxies that this updater must leave alone.
async fn service_snapshot() -> Result<Option<StatusSnapshot>, Error> {
    let mut client = match IpcClient::connect().await {
        Ok(client) => client,
        Err(IpcError::Io(error))
            if matches!(
                error.kind(),
                ErrorKind::NotFound | ErrorKind::ConnectionRefused
            ) =>
        {
            return Ok(None)
        }
        Err(error) => {
            log::warn!("[fracture] could not reach the service during desktop update: {error}");
            return Err(Error::DisconnectFailed);
        }
    };
    let responses = client
        .call(IpcCommand::GetStatus)
        .await
        .map_err(|_| Error::DisconnectFailed)?;
    extract_response(&responses, |response| match response {
        IpcResponse::Status { snapshot } => Some(snapshot.clone()),
        _ => None,
    })
    .map(Some)
    .map_err(|_| Error::DisconnectFailed)
}

fn local_proxy_port(snapshot: &StatusSnapshot) -> Option<u16> {
    (snapshot.mode == ConnectionMode::Proxy && snapshot.engine.listening && snapshot.proxy.enabled)
        .then_some(snapshot.engine.port)
}

fn has_connection_state(snapshot: &StatusSnapshot) -> bool {
    snapshot.engine.running
        || snapshot.proxy.enabled
        || snapshot.proxy.user_proxy_enabled
        || snapshot.proxy.winhttp_enabled
        || snapshot
            .tunnel
            .as_ref()
            .is_some_and(|tunnel| tunnel.routes_applied || tunnel.dns_overridden)
        || snapshot.connect_method.is_some()
}

fn is_connected(snapshot: &StatusSnapshot) -> bool {
    snapshot.engine.listening && snapshot.proxy.enabled
}

fn appimage_service_compatible(service_version: &str, release: &Version) -> bool {
    // An AppImage does not install a system daemon. The service IPC contract
    // remains compatible within a stable major/minor series.
    Version::parse(service_version).is_ok_and(|service| {
        service.pre.is_empty() && (service.major, service.minor) == (release.major, release.minor)
    })
}

fn resume_flag(app: &AppHandle) -> Result<std::path::PathBuf, Error> {
    app.path()
        .app_config_dir()
        .map(|directory| directory.join(RESUME_FILENAME))
        .map_err(|_| Error::Preferences)
}

async fn write_resume_flag(app: &AppHandle, value: bool) -> Result<(), Error> {
    crate::preferences::write_flag(&resume_flag(app)?, value)
        .await
        .map_err(|_| Error::Preferences)
}

pub(crate) async fn resume_connection_after_update(app: AppHandle) {
    let Ok(path) = resume_flag(&app) else {
        return;
    };
    match tokio::fs::try_exists(path).await {
        Ok(true) => {}
        Ok(false) => return,
        Err(error) => {
            log::warn!("[fracture] cannot read updater recovery state: {error}");
            return;
        }
    }
    let state = app.state::<UpdateState>();
    let Ok(_connection) = state.connection.acquire().await else {
        return;
    };
    // Linux and Windows native installers may still be starting the service.
    let service = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Ok(Some(snapshot)) = service_snapshot().await {
                break snapshot;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
    })
    .await;
    match service {
        Ok(snapshot) => resume_connection(&app, Some(&snapshot)).await,
        Err(_) => {
            if let Err(error) = write_resume_flag(&app, false).await {
                log::warn!("[fracture] could not clear updater recovery state: {error:?}");
            }
            log::warn!(
                "[fracture] service unavailable while restoring the connection after update"
            );
        }
    }
}

async fn resume_connection(app: &AppHandle, snapshot: Option<&StatusSnapshot>) {
    if let Err(error) = write_resume_flag(app, false).await {
        log::warn!("[fracture] could not clear updater recovery state: {error:?}");
        return;
    }
    if snapshot.is_some_and(is_connected) {
        return;
    }
    if let Err(error) = crate::commands::connect_with_existing_lease(app.clone(), None).await {
        log::warn!("[fracture] could not restore the connection after update: {error}");
    }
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
