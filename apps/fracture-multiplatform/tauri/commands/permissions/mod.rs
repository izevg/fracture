use proxy_core::ConnectionMode;

use crate::macos::service;

#[tauri::command]
pub async fn open_macos_settings(pane: service::MacosSettingsPane) -> Result<(), String> {
    tokio::task::spawn_blocking(move || service::open_settings(pane))
        .await
        .map_err(|error| error.to_string())?
}

#[derive(serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub struct DesktopPermissionsStatus {
    platform: &'static str,
    service_installed: bool,
    service_needs_approval: bool,
    service_version_mismatch: bool,
    tun_capable: bool,
    kill_switch_capable: bool,
}

#[tauri::command]
pub async fn get_desktop_permissions_status() -> Result<DesktopPermissionsStatus, String> {
    let status = super::get_status_snapshot().await.ok();
    let probe = status
        .as_ref()
        .map_or(service::ServiceProbe::Unreachable, |status| {
            service::ServiceProbe::Answered(status.service.build.clone())
        });
    let (installed, needs_approval, version_mismatch) = inspect_desktop_service(probe).await?;
    Ok(DesktopPermissionsStatus {
        platform: std::env::consts::OS,
        service_installed: installed || status.is_some(),
        service_needs_approval: needs_approval,
        service_version_mismatch: version_mismatch,
        tun_capable: status
            .is_some_and(|status| status.supported_modes.contains(&ConnectionMode::Tunnel)),
        kill_switch_capable: false,
    })
}

#[cfg(target_os = "macos")]
async fn inspect_desktop_service(
    probe: service::ServiceProbe,
) -> Result<(bool, bool, bool), String> {
    tokio::task::spawn_blocking(move || {
        let registration = service::get_registration_status().status;
        let freshness = service::get_service_freshness(probe);
        let installed = matches!(
            registration,
            service::MacosDaemonStatus::Enabled | service::MacosDaemonStatus::RequiresApproval
        ) || matches!(
            freshness.install_kind,
            service::MacosServiceInstallKind::UnsignedLaunchd
        );
        (
            installed,
            registration == service::MacosDaemonStatus::RequiresApproval,
            installed && freshness.stale,
        )
    })
    .await
    .map_err(|error| error.to_string())
}

#[cfg(not(target_os = "macos"))]
async fn inspect_desktop_service(
    probe: service::ServiceProbe,
) -> Result<(bool, bool, bool), String> {
    let installed = desktop_service_registered().await;
    let version_mismatch = matches!(probe, service::ServiceProbe::Answered(build) if build.as_ref() != Some(&super::get_app_build()));
    Ok((installed, false, version_mismatch))
}

#[cfg(target_os = "windows")]
async fn desktop_service_registered() -> bool {
    tokio::process::Command::new("sc.exe")
        .args(["query", proxy_core::consts::service::WINDOWS_SERVICE_NAME])
        .creation_flags(0x08000000)
        .output()
        .await
        .is_ok_and(|output| output.status.success())
}

#[cfg(target_os = "linux")]
async fn desktop_service_registered() -> bool {
    tokio::process::Command::new("systemctl")
        .args([
            "--system",
            "show",
            "--property=LoadState",
            "--value",
            "fracture.service",
        ])
        .output()
        .await
        .is_ok_and(|output| {
            output.status.success()
                && matches!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    "loaded" | "masked"
                )
        })
}
