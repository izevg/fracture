use tauri::AppHandle;

#[cfg(target_os = "macos")]
#[tauri::command]
pub async fn upgrade_macos_service(app: AppHandle) -> Result<bool, String> {
    use crate::macos::service::{self, MacosServiceInstallKind};

    let _lease = super::connection_lease(&app)?;
    let freshness = super::get_macos_service_freshness().await;
    if !freshness.stale {
        return Ok(false);
    }
    if matches!(
        freshness.install_kind,
        MacosServiceInstallKind::Missing | MacosServiceInstallKind::Unknown
    ) {
        return Err("Не удалось определить способ установки службы Fracture.".to_owned());
    }
    let before = super::get_status().await.ok().map(|status| status.snapshot);
    let restore_connection = before.as_ref().is_some_and(|status| status.engine.running);
    if before.is_some_and(|status| {
        status.engine.running
            || status.proxy.enabled
            || status
                .tunnel
                .is_some_and(|tunnel| tunnel.routes_applied || tunnel.dns_overridden)
    }) {
        super::disable_proxy_with_existing_lease().await?;
    }

    let result = tauri::async_runtime::spawn_blocking(move || {
        service::refresh_daemon(freshness.install_kind)
    })
    .await
    .unwrap_or_else(|_| Err("Не удалось перезапустить службу Fracture.".to_owned()));
    let ready = match result {
        Ok(()) => wait_for_current_service().await,
        Err(error) => Err(error),
    };

    if let Err(error) = ready {
        if restore_connection && super::get_status().await.is_ok() {
            if let Err(reconnect) = super::connect_with_existing_lease(app, None).await {
                log::warn!("Fracture reconnect after failed service update: {reconnect}");
            }
        }
        return Err(error);
    }

    if restore_connection {
        super::connect_with_existing_lease(app, None)
            .await
            .map_err(|error| {
                format!("Служба обновлена. Не удалось восстановить подключение. {error}")
            })?;
    }
    Ok(restore_connection)
}

#[cfg(target_os = "macos")]
async fn wait_for_current_service() -> Result<(), String> {
    use std::time::Duration;

    let expected = proxy_core::build_info!();
    tokio::time::timeout(Duration::from_secs(15), async {
        loop {
            if super::get_status()
                .await
                .is_ok_and(|status| status.snapshot.service.build.as_ref() == Some(&expected))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    })
    .await
    .map_err(|_| "Новая служба Fracture не ответила после перезапуска.".to_owned())
}

#[cfg(not(target_os = "macos"))]
#[tauri::command]
pub async fn upgrade_macos_service(_app: AppHandle) -> Result<bool, String> {
    Err("Эта операция доступна только на macOS.".to_owned())
}
