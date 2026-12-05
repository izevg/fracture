//! Windows Service Control Manager integration for `FractureService`.

use std::ffi::OsString;
use std::sync::Mutex;
use std::time::Duration;

use tokio::sync::oneshot;
use tracing::{error, info};
use windows_service::service::{
    ServiceControl, ServiceControlAccept, ServiceExitCode, ServiceState, ServiceStatus, ServiceType,
};
use windows_service::service_control_handler::{self, ServiceControlHandlerResult};
use windows_service::{define_windows_service, service_dispatcher};

use crate::runtime;

const SERVICE_NAME: &str = proxy_core::consts::service::WINDOWS_SERVICE_NAME;
const SERVICE_DISPLAY_NAME: &str = "Fracture Service";
const SERVICE_DESCRIPTION: &str =
    "Fracture system service: Xray engine lifecycle, IPC, and OS proxy management.";

/// SCM service name installed by the production MSI (`FractureService`).
pub const WINDOWS_SERVICE_NAME: &str = SERVICE_NAME;
/// Display name shown in Services MMC (matches WiX `ServiceInstall` DisplayName).
pub const WINDOWS_SERVICE_DISPLAY_NAME: &str = SERVICE_DISPLAY_NAME;
/// Service description (matches WiX `ServiceInstall` Description).
pub const WINDOWS_SERVICE_DESCRIPTION: &str = SERVICE_DESCRIPTION;

define_windows_service!(ffi_service_main, service_main);

pub fn run_as_windows_service() -> windows_service::Result<()> {
    service_dispatcher::start(SERVICE_NAME, ffi_service_main)
}

fn service_main(_arguments: Vec<OsString>) {
    if let Err(error) = run_service() {
        error!(error = %error, "Windows service exited with error");
    }
}

fn run_service() -> windows_service::Result<()> {
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let shutdown_tx = Mutex::new(Some(shutdown_tx));

    let event_handler = move |control_event| -> ServiceControlHandlerResult {
        match control_event {
            ServiceControl::Stop | ServiceControl::Shutdown => {
                if let Ok(mut guard) = shutdown_tx.lock() {
                    if let Some(tx) = guard.take() {
                        let _ = tx.send(());
                    }
                }
                ServiceControlHandlerResult::NoError
            }
            ServiceControl::Interrogate => ServiceControlHandlerResult::NoError,
            _ => ServiceControlHandlerResult::NotImplemented,
        }
    };

    let status_handle = service_control_handler::register(SERVICE_NAME, event_handler)?;

    status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::StartPending,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::from_secs(30),
        process_id: None,
    })?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|error| windows_service::Error::Winapi(std::io::Error::other(error)))?;

    status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Running,
        controls_accepted: ServiceControlAccept::STOP | ServiceControlAccept::SHUTDOWN,
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    })?;

    info!("Windows service running");

    let daemon_result = rt.block_on(async {
        runtime::run_daemon_with_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await
    });

    if let Err(error) = daemon_result {
        error!(error = %error, "daemon run loop failed");
    }

    status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::StopPending,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::from_secs(30),
        process_id: None,
    })?;

    status_handle.set_service_status(ServiceStatus {
        service_type: ServiceType::OWN_PROCESS,
        current_state: ServiceState::Stopped,
        controls_accepted: ServiceControlAccept::empty(),
        exit_code: ServiceExitCode::Win32(0),
        checkpoint: 0,
        wait_hint: Duration::default(),
        process_id: None,
    })?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_service_constants_match_msi_wix() {
        let installer = include_str!(
            "../../../../apps/fracture-multiplatform/bundle/windows/fracture-production.wxs"
        );

        let (_, install_and_rest) = installer
            .split_once("<ServiceInstall")
            .expect("service install element");
        let (attributes, _) = install_and_rest
            .split_once('>')
            .expect("service install attributes");

        for (name, value) in [
            ("Name", WINDOWS_SERVICE_NAME),
            ("DisplayName", WINDOWS_SERVICE_DISPLAY_NAME),
            ("Description", WINDOWS_SERVICE_DESCRIPTION),
        ] {
            let attribute = format!("{name}=\"{value}\"");
            assert!(
                attributes.lines().any(|line| line.trim() == attribute),
                "missing {attribute}"
            );
        }
    }
}
