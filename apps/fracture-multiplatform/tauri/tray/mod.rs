//! System tray icon and context menu.

use tauri::{
    image::Image,
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{TrayIcon, TrayIconBuilder},
    AppHandle, Runtime,
};

use crate::types::StatusView;

/// Menu item handles that need live label updates from status polling.
pub struct TrayMenu<R: Runtime> {
    pub toggle: MenuItem<R>,
    pub status: MenuItem<R>,
}

#[cfg(target_os = "macos")]
const TRAY_ICON_BYTES: &[u8] = include_bytes!("../../icons/tray/status-bar@2x.png");

#[cfg(not(target_os = "macos"))]
const TRAY_ICON_BYTES: &[u8] = include_bytes!("../../icons/tray/status-bar-windows.png");

/// Builds the tray icon and its context menu.
pub fn build_tray<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<(TrayIcon<R>, TrayMenu<R>)> {
    let toggle = MenuItem::with_id(app, "toggle", "Enable Proxy", true, None::<&str>)?;
    let status = MenuItem::with_id(app, "status", "Status: Disabled", false, None::<&str>)?;
    let update_sub =
        MenuItem::with_id(app, "update_sub", "Update Subscription", true, None::<&str>)?;
    let restart = MenuItem::with_id(app, "restart", "Restart Engine", true, None::<&str>)?;
    let settings = MenuItem::with_id(app, "settings", "Settings", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit Tray", true, None::<&str>)?;

    let sep1 = PredefinedMenuItem::separator(app)?;
    let sep2 = PredefinedMenuItem::separator(app)?;

    let menu = Menu::with_items(
        app,
        &[
            &toggle,
            &status,
            &sep1,
            &update_sub,
            &restart,
            &settings,
            &sep2,
            &quit,
        ],
    )?;

    let tray = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .icon(Image::from_bytes(TRAY_ICON_BYTES)?)
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("Fracture")
        .show_menu_on_left_click(true)
        .build(app)?;

    Ok((tray, TrayMenu { toggle, status }))
}

/// Updates toggle and status labels from the latest status snapshot.
pub fn update_tray_menu<R: Runtime>(menu: &TrayMenu<R>, status: &StatusView) {
    let _ = menu.toggle.set_text(status.toggle_text());
    let _ = menu.status.set_text(status.status_text());
}
