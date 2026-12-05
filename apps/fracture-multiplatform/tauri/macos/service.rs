//! macOS SMAppService registration for the embedded LaunchDaemon (macOS 13+).

use proxy_core::BuildInfo;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MacosSettingsPane {
    LoginItems,
    Network,
    Notifications,
    PrivacySecurity,
    FullDiskAccess,
    Firewall,
    SystemExtensions,
}

#[cfg(any(target_os = "macos", test))]
impl MacosSettingsPane {
    fn url(self) -> &'static str {
        match self {
            Self::LoginItems => "x-apple.systempreferences:com.apple.LoginItems-Settings.extension",
            Self::Network => "x-apple.systempreferences:com.apple.Network-Settings.extension",
            Self::Notifications => "x-apple.systempreferences:com.apple.Notifications-Settings.extension",
            Self::PrivacySecurity => "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension",
            Self::FullDiskAccess => "x-apple.systempreferences:com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
            Self::Firewall => "x-apple.systempreferences:com.apple.Network-Settings.extension?Firewall",
            Self::SystemExtensions => "x-apple.systempreferences:com.apple.System-Extensions-Settings.extension",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // contract variants are constructed only by the macOS adapter
pub enum MacosDaemonStatus {
    NotRegistered,
    Enabled,
    RequiresApproval,
    NotFound,
    #[cfg(not(target_os = "macos"))]
    UnsupportedOs,
    Unknown,
}

/// Legacy Access Proxy findings; produced by [`crate::macos::legacy`] (macOS only).
#[derive(Debug, Clone, Serialize)]
pub struct LegacyAccessProxyReport {
    pub detected: bool,
    pub launchd_loaded: bool,
    pub plist_present: bool,
    pub binary_present: bool,
    pub socket_present: bool,
    pub proxy_disabled_via_ipc: bool,
    pub remediation: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MacosDaemonRegistrationView {
    pub status: MacosDaemonStatus,
    pub plist_name: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy: Option<LegacyAccessProxyReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))] // contract variants are constructed only by the macOS adapter
pub enum MacosServiceInstallKind {
    Signed,
    UnsignedLaunchd,
    Missing,
    Unknown,
}

#[derive(Debug, Clone, Serialize)]
pub struct MacosServiceFreshnessView {
    pub bundled_service_mtime_ms: Option<i64>,
    pub installed_service_mtime_ms: Option<i64>,
    pub stale: bool,
    pub install_kind: MacosServiceInstallKind,
    /// Build the running service reported over IPC; `None` when unreachable or when the
    /// service predates `ServiceStatus.build`.
    pub service_build: Option<BuildInfo>,
    pub app_build: BuildInfo,
}

/// Outcome of asking the running service for its build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceProbe {
    Unreachable,
    /// The service answered; the inner value is `ServiceStatus.build` (`None` = pre-field service).
    Answered(Option<BuildInfo>),
}

impl ServiceProbe {
    fn build(&self) -> Option<BuildInfo> {
        match self {
            Self::Unreachable => None,
            Self::Answered(build) => build.clone(),
        }
    }
}

/// Version-based freshness: when the service answered, it is stale unless its build equals
/// the app's. When it is unreachable there is nothing to compare, so the file-mtime
/// heuristic (`mtime_stale`) is the fallback.
fn decide_stale(app: &BuildInfo, probe: &ServiceProbe, mtime_stale: bool) -> bool {
    match probe {
        ServiceProbe::Answered(build) => build.as_ref() != Some(app),
        ServiceProbe::Unreachable => mtime_stale,
    }
}

const PLIST_NAME: &str = proxy_core::consts::service::LAUNCHD_PLIST_NAME;

#[cfg(target_os = "macos")]
mod platform {
    use super::{
        decide_stale, MacosDaemonRegistrationView, MacosDaemonStatus, MacosServiceFreshnessView,
        MacosServiceInstallKind, ServiceProbe, PLIST_NAME,
    };
    use proxy_core::consts::service::{MACOS_UNSIGNED_RELAY_PATH, MACOS_UNSIGNED_SERVICE_PATH};
    use std::path::{Path, PathBuf};
    use std::process::Command;
    use std::time::{SystemTime, UNIX_EPOCH};

    extern "C" {
        fn fracture_sma_status() -> i32;
        fn fracture_sma_register() -> i32;
        fn fracture_sma_unregister() -> i32;
    }

    fn map_status(code: i32) -> MacosDaemonStatus {
        match code {
            0 => MacosDaemonStatus::NotRegistered,
            1 => MacosDaemonStatus::Enabled,
            2 => MacosDaemonStatus::RequiresApproval,
            3 => MacosDaemonStatus::NotFound,
            _ => MacosDaemonStatus::Unknown,
        }
    }

    fn status_message(status: MacosDaemonStatus) -> String {
        match status {
            MacosDaemonStatus::NotRegistered => {
                "Background service is not registered. Register to run Fracture without a dev install script."
            }
            MacosDaemonStatus::Enabled => "Background service is enabled.",
            MacosDaemonStatus::RequiresApproval => {
                return format!(
                    "Approval required in System Settings → General → Login Items (enable {}).",
                    proxy_core::consts::service::LAUNCHD_LABEL
                );
            }
            MacosDaemonStatus::NotFound => {
                "Service plist not found in the signed app bundle. Use a signed distributive, or install the unsigned local fallback."
            }
            MacosDaemonStatus::Unknown => "Could not determine background service status.",
        }
        .to_string()
    }

    pub fn get_registration_status() -> MacosDaemonRegistrationView {
        let sma_status = map_status(unsafe { fracture_sma_status() });
        let mut status = sma_status;
        let unsigned_launchd_loaded = launchd_service_loaded();
        if status != MacosDaemonStatus::Enabled && unsigned_launchd_loaded {
            status = MacosDaemonStatus::Enabled;
        }
        let message = if sma_status != MacosDaemonStatus::Enabled && unsigned_launchd_loaded {
            "Unsigned LaunchDaemon is installed and loaded via /Library/LaunchDaemons.".to_string()
        } else {
            status_message(status)
        };
        MacosDaemonRegistrationView {
            status,
            plist_name: PLIST_NAME.to_string(),
            message,
            legacy: None,
        }
    }

    pub async fn register_daemon() -> Result<MacosDaemonRegistrationView, String> {
        let legacy = crate::macos::legacy::prepare_legacy_cleanup().await;
        if legacy.launchd_loaded {
            return Err(legacy.remediation.clone().unwrap_or_else(|| {
                "Legacy Access Proxy is still loaded. Remove it before registering Fracture."
                    .to_string()
            }));
        }

        let code = unsafe { fracture_sma_register() };
        let mut view = get_registration_status();
        view.legacy = Some(legacy);
        match code {
            0 => Ok(view),
            1 => Ok(view),
            _ => Err(format!(
                "Failed to register background service (code {code}). {}",
                view.message
            )),
        }
    }

    pub fn unregister_daemon() -> Result<(), String> {
        if unsafe { fracture_sma_unregister() } == 0 {
            Ok(())
        } else {
            uninstall_unsigned_daemon()
        }
    }

    pub fn open_login_items_settings() -> Result<(), String> {
        open_settings(super::MacosSettingsPane::LoginItems)
    }

    pub fn open_settings(pane: super::MacosSettingsPane) -> Result<(), String> {
        open::that(pane.url())
            .or_else(|_| open::that("x-apple.systempreferences:com.apple.SystemPreferences"))
            .map_err(|error| format!("Could not open System Settings: {error}"))
    }

    pub fn get_service_freshness(probe: ServiceProbe) -> MacosServiceFreshnessView {
        let sma_status = map_status(unsafe { fracture_sma_status() });
        let unsigned_plist_present = Path::new(&format!(
            "/Library/LaunchDaemons/{}",
            proxy_core::consts::service::LAUNCHD_PLIST_NAME
        ))
        .is_file();
        let launchd_loaded = launchd_service_loaded();
        let installed_binary_present = Path::new(MACOS_UNSIGNED_SERVICE_PATH).is_file();

        let install_kind = detect_install_kind(
            sma_status,
            unsigned_plist_present,
            launchd_loaded,
            installed_binary_present,
        );

        let bundled = app_resources_dir()
            .ok()
            .map(|dir| dir.join("fracture-service"));
        let installed = PathBuf::from(MACOS_UNSIGNED_SERVICE_PATH);

        let bundled_service_mtime_ms = bundled.as_ref().and_then(|path| file_mtime_ms(path));
        let installed_service_mtime_ms = file_mtime_ms(&installed);

        let mtime_stale = match (bundled_service_mtime_ms, installed_service_mtime_ms) {
            (Some(bundled_mtime), Some(installed_mtime)) => bundled_mtime > installed_mtime,
            (Some(_), None) => install_kind != MacosServiceInstallKind::Signed,
            _ => false,
        };
        let app_build = proxy_core::build_info!();
        let stale = decide_stale(&app_build, &probe, mtime_stale);

        MacosServiceFreshnessView {
            bundled_service_mtime_ms,
            installed_service_mtime_ms,
            stale,
            install_kind,
            service_build: probe.build(),
            app_build,
        }
    }

    fn detect_install_kind(
        sma_status: MacosDaemonStatus,
        unsigned_plist_present: bool,
        launchd_loaded: bool,
        installed_binary_present: bool,
    ) -> MacosServiceInstallKind {
        if unsigned_plist_present && (launchd_loaded || installed_binary_present) {
            return MacosServiceInstallKind::UnsignedLaunchd;
        }

        if matches!(
            sma_status,
            MacosDaemonStatus::Enabled | MacosDaemonStatus::RequiresApproval
        ) {
            return MacosServiceInstallKind::Signed;
        }

        if launchd_loaded || installed_binary_present {
            return MacosServiceInstallKind::Unknown;
        }

        MacosServiceInstallKind::Missing
    }

    fn file_mtime_ms(path: &Path) -> Option<i64> {
        let modified = std::fs::metadata(path).ok()?.modified().ok()?;
        modified
            .duration_since(UNIX_EPOCH)
            .ok()
            .and_then(|value| i64::try_from(value.as_millis()).ok())
    }

    pub fn install_unsigned_daemon() -> Result<MacosDaemonRegistrationView, String> {
        install_unsigned(true)
    }

    pub fn refresh_daemon(kind: MacosServiceInstallKind) -> Result<(), String> {
        match kind {
            MacosServiceInstallKind::UnsignedLaunchd => install_unsigned(false).map(|_| ()),
            MacosServiceInstallKind::Signed => run_admin_script(
                "Fracture service restart",
                &format!(
                    "/bin/launchctl kickstart -k system/{}",
                    proxy_core::consts::service::LAUNCHD_LABEL,
                ),
            ),
            MacosServiceInstallKind::Missing | MacosServiceInstallKind::Unknown => {
                Err("Не удалось определить способ установки службы Fracture.".to_owned())
            }
        }
    }

    fn install_unsigned(migrate_legacy: bool) -> Result<MacosDaemonRegistrationView, String> {
        let resources = app_resources_dir()?;
        let service = resources.join("fracture-service");
        let xray = resources.join("xray");
        let relay = resources.join("fracture-relay");

        if !service.is_file() || !xray.is_file() || !relay.is_file() {
            return Err(format!(
                "Unsigned fallback requires bundled service, Xray and relay in {}",
                resources.display()
            ));
        }

        let script = unsigned_install_script(&service, &xray, &relay, migrate_legacy);
        run_admin_script("Fracture unsigned service install", &script)?;
        Ok(get_registration_status())
    }

    fn uninstall_unsigned_daemon() -> Result<(), String> {
        run_admin_script(
            "Fracture unsigned service uninstall",
            &unsigned_uninstall_script(),
        )
    }

    fn app_resources_dir() -> Result<PathBuf, String> {
        let exe = std::env::current_exe()
            .map_err(|error| format!("Could not locate current executable: {error}"))?;
        let macos_dir = exe
            .parent()
            .ok_or_else(|| format!("Executable has no parent: {}", exe.display()))?;
        let contents_dir = macos_dir
            .parent()
            .ok_or_else(|| format!("Executable is not inside an app bundle: {}", exe.display()))?;
        let resources = contents_dir.join("Resources");
        if resources.is_dir() {
            Ok(resources)
        } else {
            Err(format!(
                "Unsigned fallback must be run from Fracture.app; missing {}",
                resources.display()
            ))
        }
    }

    fn launchd_service_loaded() -> bool {
        Command::new("/bin/launchctl")
            .arg("print")
            .arg(format!(
                "system/{}",
                proxy_core::consts::service::LAUNCHD_LABEL
            ))
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
    }

    fn run_admin_script(label: &str, script: &str) -> Result<(), String> {
        let path = write_temp_script(script)?;
        let command = format!("/bin/zsh {}", shell_quote(&path.display().to_string()));
        let apple_script = format!(
            "do shell script {} with administrator privileges",
            applescript_string(&command)
        );

        let output = Command::new("/usr/bin/osascript")
            .args(["-e", &apple_script])
            .output()
            .map_err(|error| format!("{label}: failed to start osascript: {error}"));

        let _ = std::fs::remove_file(&path);
        let output = output?;

        if output.status.success() {
            Ok(())
        } else {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let stdout = String::from_utf8_lossy(&output.stdout);
            let detail = if stderr.trim().is_empty() {
                stdout.trim()
            } else {
                stderr.trim()
            };
            Err(format!("{label} failed: {detail}"))
        }
    }

    fn write_temp_script(script: &str) -> Result<PathBuf, String> {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| format!("System clock error: {error}"))?
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "fracture-unsigned-service-{}-{nanos}.zsh",
            std::process::id()
        ));
        std::fs::write(&path, script)
            .map_err(|error| format!("Could not write temporary admin script: {error}"))?;
        Ok(path)
    }

    fn shell_quote(value: &str) -> String {
        format!("'{}'", value.replace('\'', "'\\''"))
    }

    fn applescript_string(value: &str) -> String {
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    }

    fn unsigned_install_script(
        service: &Path,
        xray: &Path,
        relay: &Path,
        migrate_legacy: bool,
    ) -> String {
        format!(
            r#"set -euo pipefail
export PATH="/usr/bin:/bin:/usr/sbin:/sbin"

LABEL="{label}"
PLIST="/Library/LaunchDaemons/${{LABEL}}.plist"
BINARY="{service_path}"
XRAY_BIN="/usr/local/bin/fracture-xray"
RELAY_BIN="{relay_path}"
CONFIG_DIR="/usr/local/etc/fracture"
CONFIG_FILE="${{CONFIG_DIR}}/config.toml"
STATE_DIR="/usr/local/var/lib/fracture"
LOG_DIR="/usr/local/var/log/fracture"

LEGACY_LABEL="local.access.proxy"
LEGACY_PLIST="/Library/LaunchDaemons/${{LEGACY_LABEL}}.plist"
LEGACY_BINARY="/usr/local/bin/access-proxy-service"
LEGACY_SOCKET="/var/run/access-proxy.sock"

SERVICE_SRC={}
XRAY_SRC={}
RELAY_SRC={}

if [[ ! -x "${{SERVICE_SRC}}" ]]; then
  echo "missing bundled fracture-service: ${{SERVICE_SRC}}" >&2
  exit 1
fi
if [[ ! -x "${{XRAY_SRC}}" ]]; then
  echo "missing bundled xray: ${{XRAY_SRC}}" >&2
  exit 1
fi
if [[ ! -x "${{RELAY_SRC}}" ]]; then
  echo "missing bundled fracture-relay: ${{RELAY_SRC}}" >&2
  exit 1
fi

RELAY_DIR="${{RELAY_BIN%/*}}"
if [[ ! -d "${{RELAY_DIR}}" ]]; then
  /usr/bin/install -d -o root -g wheel -m 0755 "${{RELAY_DIR}}"
fi
/usr/bin/install -o root -g wheel -m 0755 "${{RELAY_SRC}}" "${{RELAY_BIN}}"

if [[ "{migrate_legacy}" == true ]]; then
  if /bin/launchctl print "system/${{LEGACY_LABEL}}" >/dev/null 2>&1; then
    /bin/launchctl bootout system "${{LEGACY_PLIST}}" || true
  fi
  /bin/rm -f "${{LEGACY_PLIST}}" "${{LEGACY_BINARY}}" "${{LEGACY_SOCKET}}"
fi

if /bin/launchctl print "system/${{LABEL}}" >/dev/null 2>&1; then
  /bin/launchctl bootout system "${{PLIST}}" || true
fi

/usr/bin/install -d -o root -g wheel -m 0755 "${{CONFIG_DIR}}" "${{STATE_DIR}}" "${{LOG_DIR}}"
/usr/bin/install -o root -g wheel -m 0755 "${{SERVICE_SRC}}" "${{BINARY}}"
/usr/bin/install -o root -g wheel -m 0755 "${{XRAY_SRC}}" "${{XRAY_BIN}}"

if [[ ! -f "${{CONFIG_FILE}}" ]]; then
  /bin/cat > "${{CONFIG_FILE}}" <<'EOF'
local_port = {port}
managed_network_services = ["Wi-Fi"]
EOF
  /usr/sbin/chown root:wheel "${{CONFIG_FILE}}"
  /bin/chmod 0644 "${{CONFIG_FILE}}"
fi

TMP_PLIST="$(/usr/bin/mktemp)"
/bin/cat > "${{TMP_PLIST}}" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key>
  <string>${{LABEL}}</string>
  <key>ProgramArguments</key>
  <array>
    <string>${{BINARY}}</string>
  </array>
  <key>EnvironmentVariables</key>
  <dict>
    <key>FRACTURE_CONFIG</key>
    <string>${{CONFIG_FILE}}</string>
    <key>FRACTURE_STATE_DIR</key>
    <string>${{STATE_DIR}}</string>
    <key>FRACTURE_SOCKET_GROUP</key>
    <string>staff</string>
    <key>FRACTURE_XRAY</key>
    <string>${{XRAY_BIN}}</string>
    <key>RUST_LOG</key>
    <string>info</string>
  </dict>
  <key>RunAtLoad</key>
  <true/>
  <key>KeepAlive</key>
  <true/>
  <key>WorkingDirectory</key>
  <string>${{STATE_DIR}}</string>
  <key>StandardOutPath</key>
  <string>${{LOG_DIR}}/stdout.log</string>
  <key>StandardErrorPath</key>
  <string>${{LOG_DIR}}/stderr.log</string>
</dict>
</plist>
EOF
/usr/bin/install -o root -g wheel -m 0644 "${{TMP_PLIST}}" "${{PLIST}}"
/bin/rm -f "${{TMP_PLIST}}"

/bin/launchctl bootstrap system "${{PLIST}}"
/bin/launchctl enable "system/${{LABEL}}"
/bin/launchctl kickstart -k "system/${{LABEL}}"
"#,
            shell_quote(&service.display().to_string()),
            shell_quote(&xray.display().to_string()),
            shell_quote(&relay.display().to_string()),
            label = proxy_core::consts::service::LAUNCHD_LABEL,
            service_path = MACOS_UNSIGNED_SERVICE_PATH,
            relay_path = MACOS_UNSIGNED_RELAY_PATH,
            port = proxy_core::consts::net::DEFAULT_MIXED_PORT,
        )
    }

    fn unsigned_uninstall_script() -> String {
        format!(
            r#"set -euo pipefail
export PATH="/usr/bin:/bin:/usr/sbin:/sbin"

LABEL="{label}"
PLIST="/Library/LaunchDaemons/${{LABEL}}.plist"
IPC_SOCKET="{socket}"
RELAY_BIN="{relay_path}"

if /bin/launchctl print "system/${{LABEL}}" >/dev/null 2>&1; then
  /bin/launchctl bootout system "${{PLIST}}" || true
fi
/bin/rm -f "${{PLIST}}" "${{IPC_SOCKET}}" "${{RELAY_BIN}}"
"#,
            label = proxy_core::consts::service::LAUNCHD_LABEL,
            socket = proxy_core::consts::service::UNIX_SOCKET_PATH,
            relay_path = MACOS_UNSIGNED_RELAY_PATH,
        )
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn unsigned_installer_provisions_relay_before_bootstrap() {
            let resources = Path::new("/Applications/Fracture.app/Contents/Resources");

            let script = unsigned_install_script(
                &resources.join("fracture-service"),
                &resources.join("xray"),
                &resources.join("fracture-relay"),
                true,
            );

            let validation = script
                .find("if [[ ! -x \"${RELAY_SRC}\" ]]")
                .expect("validate the packaged relay");
            let install = script
                .find("/usr/bin/install -o root -g wheel -m 0755 \"${RELAY_SRC}\" \"${RELAY_BIN}\"")
                .expect("install relay with root ownership");
            let bootout = script.find("/bin/launchctl bootout").expect("bootout");
            assert!(validation < install && install < bootout);
            assert!(
                script.contains("RELAY_BIN=\"/Library/PrivilegedHelperTools/io.fracture.relay\"")
            );
            assert!(script.contains(
                "RELAY_SRC='/Applications/Fracture.app/Contents/Resources/fracture-relay'"
            ));
        }

        #[test]
        fn detect_install_kind_prefers_unsigned_launchd_plist() {
            assert_eq!(
                detect_install_kind(MacosDaemonStatus::Enabled, true, true, true,),
                MacosServiceInstallKind::UnsignedLaunchd,
            );
        }

        #[test]
        fn detect_install_kind_recognizes_signed_registration() {
            assert_eq!(
                detect_install_kind(MacosDaemonStatus::Enabled, false, false, false,),
                MacosServiceInstallKind::Signed,
            );
        }

        #[test]
        fn detect_install_kind_marks_missing_install() {
            assert_eq!(
                detect_install_kind(MacosDaemonStatus::NotRegistered, false, false, false,),
                MacosServiceInstallKind::Missing,
            );
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod platform {
    use super::{MacosDaemonRegistrationView, MacosDaemonStatus, PLIST_NAME};

    pub fn get_registration_status() -> MacosDaemonRegistrationView {
        MacosDaemonRegistrationView {
            status: MacosDaemonStatus::UnsupportedOs,
            plist_name: PLIST_NAME.to_string(),
            message: "macOS background service management is only available on macOS.".to_string(),
            legacy: None,
        }
    }

    pub async fn register_daemon() -> Result<MacosDaemonRegistrationView, String> {
        Err(get_registration_status().message)
    }

    pub fn unregister_daemon() -> Result<(), String> {
        Err("macOS background service management is only available on macOS.".to_string())
    }

    pub fn open_login_items_settings() -> Result<(), String> {
        Err("macOS background service management is only available on macOS.".to_string())
    }

    pub fn open_settings(_: super::MacosSettingsPane) -> Result<(), String> {
        Err("macOS System Settings is only available on macOS.".to_string())
    }

    pub fn install_unsigned_daemon() -> Result<MacosDaemonRegistrationView, String> {
        Err("macOS unsigned service fallback is only available on macOS.".to_string())
    }

    pub fn get_service_freshness(probe: super::ServiceProbe) -> super::MacosServiceFreshnessView {
        let app_build = proxy_core::build_info!();
        super::MacosServiceFreshnessView {
            bundled_service_mtime_ms: None,
            installed_service_mtime_ms: None,
            stale: super::decide_stale(&app_build, &probe, false),
            install_kind: super::MacosServiceInstallKind::Missing,
            service_build: probe.build(),
            app_build,
        }
    }
}

#[cfg(target_os = "macos")]
pub use platform::refresh_daemon;

pub use platform::{
    get_registration_status, get_service_freshness, install_unsigned_daemon,
    open_login_items_settings, open_settings, register_daemon, unregister_daemon,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn build(sha: &str) -> BuildInfo {
        BuildInfo::new("1.0.6", sha)
    }

    #[test]
    fn system_settings_panes_deserialize_and_use_extension_urls() {
        for (pane, suffix) in [
            ("login_items", "com.apple.LoginItems-Settings.extension"),
            ("network", "com.apple.Network-Settings.extension"),
            (
                "notifications",
                "com.apple.Notifications-Settings.extension",
            ),
            (
                "privacy_security",
                "com.apple.settings.PrivacySecurity.extension",
            ),
            (
                "full_disk_access",
                "com.apple.settings.PrivacySecurity.extension?Privacy_AllFiles",
            ),
            ("firewall", "com.apple.Network-Settings.extension?Firewall"),
            (
                "system_extensions",
                "com.apple.System-Extensions-Settings.extension",
            ),
        ] {
            let parsed: MacosSettingsPane =
                serde_json::from_value(serde_json::json!(pane)).unwrap();
            assert_eq!(parsed.url(), format!("x-apple.systempreferences:{suffix}"));
        }
    }

    #[test]
    fn equal_builds_are_not_stale_even_if_mtime_says_stale() {
        let probe = ServiceProbe::Answered(Some(build("aaa")));
        assert!(!decide_stale(&build("aaa"), &probe, true));
    }

    #[test]
    fn differing_sha_or_version_is_stale_even_if_mtime_says_fresh() {
        let probe = ServiceProbe::Answered(Some(build("bbb")));
        assert!(decide_stale(&build("aaa"), &probe, false));
        let older = ServiceProbe::Answered(Some(BuildInfo::new("0.1.0", "aaa")));
        assert!(decide_stale(&build("aaa"), &older, false));
    }

    #[test]
    fn answering_service_without_build_is_stale() {
        assert!(decide_stale(
            &build("aaa"),
            &ServiceProbe::Answered(None),
            false
        ));
    }

    #[test]
    fn unreachable_service_falls_back_to_mtime() {
        assert!(decide_stale(
            &build("aaa"),
            &ServiceProbe::Unreachable,
            true
        ));
        assert!(!decide_stale(
            &build("aaa"),
            &ServiceProbe::Unreachable,
            false
        ));
    }
}
