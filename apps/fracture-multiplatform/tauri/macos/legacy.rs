//! macOS legacy Access Proxy detection and best-effort cleanup before SMAppService registration.

use std::path::Path;
use std::process::Command;

use proxy_core::IpcCommand;
use proxy_ipc::paths::legacy;
use proxy_ipc::IpcClient;

use crate::macos::service::LegacyAccessProxyReport;

const LEGACY_LABEL: &str = "local.access.proxy";
const LEGACY_PLIST: &str = "/Library/LaunchDaemons/local.access.proxy.plist";
const LEGACY_BINARY: &str = "/usr/local/bin/access-proxy-service";

pub async fn assess_legacy_access_proxy() -> LegacyAccessProxyReport {
    let launchd_loaded = launchctl_print_succeeds(LEGACY_LABEL);
    let plist_present = Path::new(LEGACY_PLIST).exists();
    let binary_present = Path::new(LEGACY_BINARY).is_file();
    let socket_present = Path::new(legacy::UNIX_SOCKET).exists();
    let detected = launchd_loaded || plist_present || binary_present || socket_present;

    let remediation = if detected {
        Some(
            "Legacy Access Proxy artifacts remain. Disable proxy in any old tray, then remove \
             the legacy service with administrator access (see docs/development/troubleshooting.md — \
             Legacy Access Proxy conflict)."
                .to_string(),
        )
    } else {
        None
    };

    LegacyAccessProxyReport {
        detected,
        launchd_loaded,
        plist_present,
        binary_present,
        socket_present,
        proxy_disabled_via_ipc: false,
        remediation,
    }
}

pub async fn prepare_legacy_cleanup() -> LegacyAccessProxyReport {
    let mut report = assess_legacy_access_proxy().await;
    if !report.detected {
        return report;
    }

    report.proxy_disabled_via_ipc = disable_legacy_proxy_via_ipc().await;
    let _ = attempt_launchctl_bootout();

    if report.launchd_loaded && launchctl_print_succeeds(LEGACY_LABEL) {
        report.remediation = Some(
            "Legacy Access Proxy is still loaded in launchd. An administrator must remove it \
             before Fracture can run reliably: sudo ./scripts/dev/uninstall/macos.sh or manual \
             bootout of system/local.access.proxy."
                .to_string(),
        );
    }

    report
}

fn launchctl_print_succeeds(label: &str) -> bool {
    Command::new("/bin/launchctl")
        .args(["print", &format!("system/{label}")])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

async fn disable_legacy_proxy_via_ipc() -> bool {
    match IpcClient::connect_to(legacy::UNIX_SOCKET).await {
        Ok(mut client) => client
            .call(IpcCommand::DisableProxy)
            .await
            .map(|responses| {
                responses
                    .iter()
                    .any(|response| matches!(response, proxy_core::IpcResponse::Ok))
            })
            .unwrap_or(false),
        Err(_) => false,
    }
}

fn attempt_launchctl_bootout() -> bool {
    Command::new("/bin/launchctl")
        .args(["bootout", "system", LEGACY_PLIST])
        .status()
        .map(|status| status.success())
        .unwrap_or(false)
}
