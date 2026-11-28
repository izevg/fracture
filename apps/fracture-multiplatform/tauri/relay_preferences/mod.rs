use std::path::PathBuf;

use tauri::{AppHandle, Manager};
use tokio::fs;

use crate::preferences::write_flag;

fn preference_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|directory| directory.join("allow-relay-fallback"))
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn get_allow_relay_fallback(app: AppHandle) -> Result<bool, String> {
    fs::try_exists(preference_path(&app)?)
        .await
        .map_err(|error| error.to_string())
}

#[tauri::command]
pub async fn set_allow_relay_fallback(app: AppHandle, enabled: bool) -> Result<(), String> {
    let path = preference_path(&app)?;
    write_flag(&path, enabled)
        .await
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn relay_preference_is_off_until_explicitly_enabled_and_can_be_revoked() {
        let directory = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let path = directory.join("allow-relay-fallback");

        let initially_enabled = fs::try_exists(&path).await.unwrap();
        write_flag(&path, true).await.unwrap();
        let explicitly_enabled = fs::try_exists(&path).await.unwrap();
        write_flag(&path, false).await.unwrap();
        let enabled_after_revocation = fs::try_exists(&path).await.unwrap();
        fs::remove_dir(&directory).await.unwrap();

        assert!(!initially_enabled);
        assert!(explicitly_enabled);
        assert!(!enabled_after_revocation);
    }
}
