//! Fracture Tauri tray application — tray menu, settings window, and IPC bridge.

#[cfg(any(mobile, test))]
mod android;
#[cfg(desktop)]
mod commands;
mod external;
#[cfg(desktop)]
mod ipc;
#[cfg(desktop)]
mod macos;
#[cfg(any(mobile, test))]
#[cfg_attr(not(mobile), allow(dead_code))]
mod mobile;
mod preferences;
mod relay_auth;
mod relay_preferences;
#[cfg(test)]
mod stamp;
#[cfg(desktop)]
mod tray;
mod tv_pair;
#[cfg(desktop)]
mod types;
#[cfg(desktop)]
mod update;
#[cfg(target_os = "android")]
#[path = "update/android/mod.rs"]
mod update;
#[cfg(desktop)]
mod windows;

#[cfg(desktop)]
use std::sync::{Arc, Mutex};
#[cfg(desktop)]
use std::time::Duration;

use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};

#[cfg(desktop)]
use tauri::{menu::MenuEvent, tray::TrayIcon, Emitter, WindowEvent};

#[cfg(desktop)]
use types::StatusView;

#[cfg(desktop)]
use tray::TrayMenu;

/// Shared application state for status polling and tray menu updates.
#[cfg(desktop)]
pub struct AppState {
    pub last_status: Arc<Mutex<Option<StatusView>>>,
    pub tray_menu: Arc<Mutex<Option<TrayMenu<tauri::Wry>>>>,
    pub tray_icon: Arc<Mutex<Option<TrayIcon<tauri::Wry>>>>,
    pub recovery_state: Arc<Mutex<commands::health::RecoveryState>>,
}

#[cfg(desktop)]
const SETTINGS_WINDOW_VISIBILITY_EVENT: &str = "settings-window-visibility";

#[cfg(desktop)]
#[derive(Clone, serde::Serialize)]
struct SettingsWindowVisibility {
    visible: bool,
}

#[cfg(desktop)]
fn emit_settings_window_visibility(app: &tauri::AppHandle, visible: bool) {
    let _ = app.emit(
        SETTINGS_WINDOW_VISIBILITY_EVENT,
        SettingsWindowVisibility { visible },
    );
}

#[cfg(all(desktop, target_os = "linux"))]
pub use update::maybe_run_package_helper;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(desktop)]
    {
        tauri::Builder::default()
            .manage(update::UpdateState::default())
            .setup(setup_desktop)
            .invoke_handler(tauri::generate_handler![
                commands::get_status,
                commands::permissions::get_desktop_permissions_status,
                commands::permissions::open_macos_settings,
                external::open_external_url,
                tv_pair::start_tv_pairing,
                tv_pair::stop_tv_pairing,
                tv_pair::get_tv_pairing_status,
                relay_preferences::get_allow_relay_fallback,
                relay_preferences::set_allow_relay_fallback,
                relay_auth::get_vk_auth_status,
                relay_auth::start_vk_login,
                relay_auth::open_vk_auth_in_browser,
                relay_auth::complete_vk_login_from_url,
                relay_auth::logout_vk,
                relay_auth::test_vk_turn_credentials,
                commands::connect,
                commands::disable_proxy,
                commands::restart_engine,
                commands::get_config,
                commands::save_config,
                commands::get_rules,
                commands::save_rules,
                commands::install_subscription,
                commands::update_subscription,
                commands::delete_subscription,
                commands::select_profile,
                commands::compute_apply_summary,
                commands::open_logs,
                commands::tail_logs,
                commands::get_metrics,
                commands::get_metrics_history,
                commands::get_transport_paths,
                commands::compare_transport_paths,
                commands::get_macos_daemon_status,
                commands::get_macos_service_freshness,
                commands::get_app_build,
                update::check_desktop_update,
                update::install_desktop_update,
                update::open_desktop_releases,
                update::preferences::get_automatic_update_checks,
                update::preferences::set_automatic_update_checks,
                update::preferences::get_desktop_update_notice,
                commands::register_macos_daemon,
                commands::install_unsigned_macos_daemon,
                commands::macos_update::upgrade_macos_service,
                commands::unregister_macos_daemon,
                commands::open_macos_login_items_settings,
                commands::open_windows_services,
                commands::preview_xray_config,
                commands::get_app_surface,
            ])
            .build(tauri::generate_context!())
            .expect("error while building tauri application")
            .run(|app, event| {
                if matches!(event, tauri::RunEvent::Resumed) {
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        poll_and_update_status_with_wake(&app, true).await;
                    });
                }
            });
    }

    #[cfg(mobile)]
    {
        android::logger::init();
        let builder = tauri::Builder::default()
            .plugin(android::settings_plugin::init())
            .plugin(android::vpn_plugin::init())
            .plugin(android::relay_auth::init());
        #[cfg(target_os = "android")]
        let builder = builder
            .plugin(android::update::init())
            .manage(update::UpdateState::default());
        builder
            .setup(setup_mobile)
            .invoke_handler(tauri::generate_handler![
                external::open_external_url,
                tv_pair::start_tv_pairing,
                tv_pair::stop_tv_pairing,
                tv_pair::get_tv_pairing_status,
                relay_preferences::get_allow_relay_fallback,
                relay_preferences::set_allow_relay_fallback,
                relay_auth::get_vk_auth_status,
                relay_auth::start_vk_login,
                relay_auth::open_vk_auth_in_browser,
                relay_auth::complete_vk_login_from_url,
                relay_auth::logout_vk,
                relay_auth::test_vk_turn_credentials,
                #[cfg(target_os = "android")]
                update::check_desktop_update,
                #[cfg(target_os = "android")]
                update::install_desktop_update,
                #[cfg(target_os = "android")]
                update::open_desktop_releases,
                #[cfg(target_os = "android")]
                update::preferences::get_automatic_update_checks,
                #[cfg(target_os = "android")]
                update::preferences::set_automatic_update_checks,
                #[cfg(target_os = "android")]
                update::preferences::get_desktop_update_notice,
                mobile::get_mobile_runtime_status,
                mobile::get_android_permission_status,
                mobile::open_android_settings,
                mobile::get_device_profile,
                mobile::preview_android_xray_config,
                mobile::preview_xray_config,
                mobile::install_android_subscription,
                mobile::get_stored_android_subscription,
                mobile::delete_android_subscription,
                mobile::update_android_subscription,
                mobile::select_android_profile,
                mobile::check_android_vpn_permission,
                mobile::prepare_android_vpn,
                mobile::start_android_vpn,
                mobile::stop_android_vpn,
                mobile::get_android_vpn_status,
                mobile::get_android_vpn_logs,
                mobile::get_android_vpn_metrics,
                mobile::get_android_vpn_metrics_history,
                mobile::get_android_transport_paths,
                mobile::compare_android_transport_paths,
                mobile::get_android_routing,
                mobile::save_android_routing,
                mobile::get_mobile_onboarding,
                mobile::save_mobile_onboarding,
                mobile::get_app_surface,
            ])
            .build(tauri::generate_context!())
            .expect("error while building tauri application")
            .run(|_app, _event| {});
    }
}

#[cfg(desktop)]
fn setup_desktop(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    app.set_activation_policy(tauri::ActivationPolicy::Regular);

    if let Ok(exe) = std::env::current_exe() {
        if let Err(error) = windows::autostart::ensure_tray_autostart(&exe) {
            eprintln!("tray autostart registration skipped: {error}");
        }
    }

    let settings = if let Some(window) = app.get_webview_window("settings") {
        window
    } else {
        WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
            .title("Fracture Settings")
            .inner_size(820.0, 760.0)
            .visible(true)
            .build()?
    };
    let _ = settings.show();
    let _ = settings.set_focus();

    let settings_window = settings.clone();
    let focus_app = app.handle().clone();
    let visibility_app = app.handle().clone();
    settings.on_window_event(move |event| {
        if let WindowEvent::Focused(true) = event {
            let app = focus_app.clone();
            tauri::async_runtime::spawn(async move {
                poll_and_update_status_with_wake(&app, true).await;
            });
        }
        if let WindowEvent::CloseRequested { api, .. } = event {
            let _ = settings_window.hide();
            api.prevent_close();
            emit_settings_window_visibility(&visibility_app, false);
        }
    });

    emit_settings_window_visibility(app.handle(), true);

    #[cfg(target_os = "macos")]
    macos::wake::observe_wake(app.handle().clone());

    let app_state = AppState {
        last_status: Arc::new(Mutex::new(None)),
        tray_menu: Arc::new(Mutex::new(None)),
        tray_icon: Arc::new(Mutex::new(None)),
        recovery_state: Arc::new(Mutex::new(commands::health::RecoveryState::default())),
    };

    let (tray, tray_menu) = tray::build_tray(app.handle())?;
    *app_state.tray_menu.lock().expect("tray menu lock") = Some(tray_menu);
    *app_state.tray_icon.lock().expect("tray icon lock") = Some(tray);
    app.manage(app_state);

    let app_handle = app.handle().clone();
    update::preferences::start_automatic_checks(app_handle.clone());
    tauri::async_runtime::spawn(update::resume_connection_after_update(app_handle.clone()));
    spawn_status_poller(app_handle);
    register_menu_events(app.handle());

    Ok(())
}

#[cfg(mobile)]
fn setup_mobile(app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    app.manage(mobile::MobileFoundationState::default());
    #[cfg(target_os = "android")]
    update::preferences::start_automatic_checks(app.handle().clone());

    if let Ok(Some(stored)) = mobile::discovery::load_subscription(&app.handle()) {
        if let Some(state) = app.try_state::<mobile::MobileFoundationState>() {
            *state.subscription.lock().expect("mobile subscription lock") = Some(stored);
        }
    }

    if let Some(window) = app.get_webview_window("settings") {
        let _ = window.show();
    } else {
        WebviewWindowBuilder::new(app, "settings", WebviewUrl::App("index.html".into()))
            .title("Fracture")
            .inner_size(820.0, 760.0)
            .visible(true)
            .build()?;
    }
    Ok(())
}

#[cfg(desktop)]
fn register_menu_events(app: &tauri::AppHandle) {
    let app_handle = app.clone();
    app.on_menu_event(move |_app, event| {
        handle_menu_event(&app_handle, event);
    });
}

#[cfg(desktop)]
fn spawn_status_poller(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        poll_and_update_status(&app).await;
        let mut interval = tokio::time::interval(Duration::from_secs(4));
        loop {
            interval.tick().await;
            poll_and_update_status(&app).await;
        }
    });
}

#[cfg(desktop)]
async fn poll_and_update_status(app: &tauri::AppHandle) {
    poll_and_update_status_with_wake(app, false).await;
}

#[cfg(desktop)]
async fn poll_and_update_status_with_wake(app: &tauri::AppHandle, reset_cooldown: bool) {
    if reset_cooldown {
        if let Some(state) = app.try_state::<AppState>() {
            state
                .recovery_state
                .lock()
                .expect("recovery state lock")
                .reset_cooldown();
        }
    }

    let mut status = fetch_status_view().await;

    let recovery_kind = commands::health::assess_health(&status.snapshot);
    let mut attempted_recovery = false;

    if recovery_kind.is_none() {
        if let Some(app_state) = app.try_state::<AppState>() {
            app_state
                .recovery_state
                .lock()
                .expect("recovery state lock")
                .record_healthy();
        }
    } else if let Ok(_lease) = commands::connection_lease(app) {
        status = fetch_status_view().await;
        let recovery_kind = commands::health::assess_health(&status.snapshot);
        let should_attempt = app
            .try_state::<AppState>()
            .map(|app_state| {
                let mut recovery = app_state
                    .recovery_state
                    .lock()
                    .expect("recovery state lock");
                recovery_kind
                    .filter(|_| recovery.should_attempt())
                    .map(|kind| recovery.begin_attempt(kind))
                    .is_some()
            })
            .unwrap_or(false);

        if let Some(kind) = recovery_kind.filter(|_| should_attempt) {
            attempted_recovery = true;
            if let Some(app_state) = app.try_state::<AppState>() {
                let recovery = app_state
                    .recovery_state
                    .lock()
                    .expect("recovery state lock");
                let mut recovering_status = status.clone();
                commands::health::apply_recovery_hint(&mut recovering_status, &recovery);
                publish_status(app, recovering_status);
            }
            let result = commands::health::attempt_recovery(app, kind).await;
            if let Some(app_state) = app.try_state::<AppState>() {
                let mut recovery = app_state
                    .recovery_state
                    .lock()
                    .expect("recovery state lock");
                if result.is_ok() {
                    recovery.record_success();
                } else {
                    if let Err(error) = result {
                        eprintln!("health recovery failed: {error}");
                    }
                    recovery.record_failure();
                }
            }
        }
    }

    if attempted_recovery {
        status = fetch_status_view().await;
    }

    if let Some(app_state) = app.try_state::<AppState>() {
        let recovery = app_state
            .recovery_state
            .lock()
            .expect("recovery state lock");
        commands::health::apply_recovery_hint(&mut status, &recovery);
    }

    publish_status(app, status);
}

#[cfg(desktop)]
async fn fetch_status_view() -> StatusView {
    match commands::get_status().await {
        Ok(status) => status,
        Err(message) => {
            let mut snapshot = proxy_core::StatusSnapshot {
                service: proxy_core::ServiceStatus {
                    state: proxy_core::ServiceState::Error,
                    last_error: Some(message),
                    ..Default::default()
                },
                ..Default::default()
            };
            commands::enrich_offline_user_proxy_status(&mut snapshot).await;
            StatusView::from_snapshot(snapshot)
        }
    }
}

#[cfg(desktop)]
fn publish_status(app: &tauri::AppHandle, status: StatusView) {
    if let Some(state) = app.try_state::<AppState>() {
        *state.last_status.lock().expect("status lock") = Some(status.clone());

        if let Some(menu) = state.tray_menu.lock().expect("tray menu lock").as_ref() {
            tray::update_tray_menu(menu, &status);
        }
    }

    let _ = app.emit("status-updated", &status);
}

#[cfg(desktop)]
fn handle_menu_event(app: &tauri::AppHandle, event: MenuEvent) {
    let id = event.id().0.as_str();
    let app = app.clone();

    match id {
        "toggle" => {
            tauri::async_runtime::spawn(async move {
                let Ok(_lease) = commands::connection_lease(&app) else {
                    return;
                };
                let enabled = match commands::get_status().await {
                    Ok(status) => status.proxy_enabled(),
                    Err(_) => false,
                };

                let result = if enabled {
                    commands::disable_proxy_with_existing_lease().await
                } else {
                    commands::connect_with_existing_lease(app.clone(), None).await
                };

                if let Err(error) = result {
                    eprintln!("toggle proxy failed: {error}");
                }

                poll_and_update_status(&app).await;
            });
        }
        "update_sub" => {
            tauri::async_runtime::spawn(async move {
                if let Err(error) = commands::update_subscription(app.clone()).await {
                    eprintln!("update subscription failed: {error}");
                }
                poll_and_update_status(&app).await;
            });
        }
        "restart" => {
            tauri::async_runtime::spawn(async move {
                if let Err(error) = commands::restart_engine(app.clone()).await {
                    eprintln!("restart engine failed: {error}");
                }
                poll_and_update_status(&app).await;
            });
        }
        "settings" => {
            if let Some(window) = app.get_webview_window("settings") {
                let _ = window.show();
                let _ = window.set_focus();
                emit_settings_window_visibility(&app, true);
            }
        }
        "quit" => {
            app.exit(0);
        }
        _ => {}
    }
}
