use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};
use tokio::fs;
use tokio::time::{interval_at, Instant, MissedTickBehavior};

use proxy_core::consts::updater::DESKTOP_UPDATE_NOTICE_EVENT;
use proxy_core::update::{DesktopUpdate, DesktopUpdateError as Error};

use crate::preferences::write_flag;

use super::UpdateState;

const FLAG_FILENAME: &str = "automatic-desktop-update-checks";
const STARTUP_DELAY: Duration = Duration::from_secs(10);
const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Default)]
pub(super) struct Preferences {
    write: tokio::sync::Mutex<()>,
    notice: Mutex<Option<DesktopUpdate>>,
}

fn path(app: &AppHandle) -> Result<PathBuf, Error> {
    app.path()
        .app_config_dir()
        .map(|directory| directory.join(FLAG_FILENAME))
        .map_err(|_| Error::Preferences)
}

async fn enabled(path: &Path) -> Result<bool, Error> {
    fs::try_exists(path).await.map_err(|_| Error::Preferences)
}

#[tauri::command]
pub async fn get_automatic_update_checks(app: AppHandle) -> Result<bool, Error> {
    enabled(&path(&app)?).await
}

#[tauri::command]
pub async fn set_automatic_update_checks(
    app: AppHandle,
    state: State<'_, UpdateState>,
    enabled: bool,
) -> Result<(), Error> {
    let _guard = state.preferences.write.lock().await;
    write_flag(&path(&app)?, enabled)
        .await
        .map_err(|_| Error::Preferences)?;
    if enabled {
        tauri::async_runtime::spawn(run_check(app));
    } else {
        publish(&app, &state.preferences, None)?;
    }
    Ok(())
}

#[tauri::command]
pub fn get_desktop_update_notice(
    state: State<'_, UpdateState>,
) -> Result<Option<DesktopUpdate>, Error> {
    state
        .preferences
        .notice
        .lock()
        .map(|notice| notice.clone())
        .map_err(|_| Error::Busy)
}

pub(crate) fn start_automatic_checks(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = interval_at(Instant::now() + STARTUP_DELAY, CHECK_INTERVAL);
        interval.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            run_check(app.clone()).await;
        }
    });
}

async fn run_check(app: AppHandle) {
    if let Err(error) = check_if_enabled(&app).await {
        if error != Error::Busy {
            log::warn!("[fracture] automatic update check failed: {error:?}");
        }
    }
}

async fn check_if_enabled(app: &AppHandle) -> Result<(), Error> {
    let flag = path(app)?;
    if !enabled(&flag).await? {
        return Ok(());
    }
    let state = app.state::<UpdateState>();
    let result = super::check(app, &state, true).await?;
    let notice = match result {
        update @ DesktopUpdate::Available { .. } => Some(update),
        _ => None,
    };
    // Recheck consent after network I/O while serialized with preference changes.
    let _guard = state.preferences.write.lock().await;
    if enabled(&flag).await? {
        publish(app, &state.preferences, notice)?;
    }
    Ok(())
}

fn publish(
    app: &AppHandle,
    preferences: &Preferences,
    notice: Option<DesktopUpdate>,
) -> Result<(), Error> {
    {
        let mut previous = preferences.notice.lock().map_err(|_| Error::Busy)?;
        if *previous == notice {
            return Ok(());
        }
        *previous = notice.clone();
    }
    if let Err(error) = app.emit(DESKTOP_UPDATE_NOTICE_EVENT, notice) {
        log::warn!("[fracture] cannot emit desktop update notice: {error}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn auto_check_is_disabled_until_opted_in_and_stays_disabled_after_revocation() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("config").join(FLAG_FILENAME);

        assert_eq!(enabled(&path).await, Ok(false));
        write_flag(&path, true).await.unwrap();
        assert_eq!(enabled(&path).await, Ok(true));
        write_flag(&path, false).await.unwrap();
        assert_eq!(enabled(&path).await, Ok(false));
    }
}
