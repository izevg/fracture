//! Trusted platform-specific resolution of the `fracture-relay` sidecar binary.
//!
//! Async callers always run resolution on a blocking worker via
//! [`crate::actor::desktop_relay_executable`] so `current_exe()` and Windows/Linux
//! `Path::is_file()` never stall the Tokio executor. Absence is not permanently
//! cached, so installing or repairing a sidecar takes effect on the next check.

#[cfg(any(target_os = "macos", target_os = "windows", target_os = "linux", test))]
use std::path::Path;
use std::path::PathBuf;

#[cfg(any(target_os = "linux", test))]
const LINUX_TRUSTED_RELAY_DIRS: &[&str] = &[
    "/usr/lib/fracture",
    "/usr/libexec/fracture",
    "/usr/bin",
    "/usr/local/bin",
    "/usr/local/lib/fracture",
    "/usr/local/libexec/fracture",
    "/opt/fracture",
    "/opt/fracture/bin",
];

pub(crate) fn relay_executable() -> Option<PathBuf> {
    resolve_relay_executable_sync()
}

#[cfg(target_os = "macos")]
fn resolve_relay_executable_sync() -> Option<PathBuf> {
    relay_executable_for_macos_service(&std::env::current_exe().ok()?)
}

#[cfg(target_os = "windows")]
fn resolve_relay_executable_sync() -> Option<PathBuf> {
    filter_existing_relay_file(relay_executable_for_windows_service(
        &std::env::current_exe().ok()?,
    ))
}

#[cfg(target_os = "linux")]
fn resolve_relay_executable_sync() -> Option<PathBuf> {
    filter_existing_relay_file(relay_executable_for_linux_service(
        &std::env::current_exe().ok()?,
    ))
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
fn resolve_relay_executable_sync() -> Option<PathBuf> {
    None
}

#[cfg(any(target_os = "windows", target_os = "linux", test))]
pub(super) fn filter_existing_relay_file(candidate: Option<PathBuf>) -> Option<PathBuf> {
    candidate.filter(|path| path.is_file())
}

#[cfg(any(target_os = "macos", test))]
pub(super) fn relay_executable_for_macos_service(executable: &Path) -> Option<PathBuf> {
    use proxy_core::consts::service::{MACOS_UNSIGNED_RELAY_PATH, MACOS_UNSIGNED_SERVICE_PATH};

    if executable == Path::new(MACOS_UNSIGNED_SERVICE_PATH) {
        return Some(PathBuf::from(MACOS_UNSIGNED_RELAY_PATH));
    }

    // SMAppService runs the daemon next to the relay in Contents/Resources.
    let resources = executable.parent()?;
    let contents = resources.parent()?;
    let app = contents.parent()?;
    if resources.file_name()? != "Resources"
        || contents.file_name()? != "Contents"
        || app.extension()? != "app"
    {
        return None;
    }
    Some(resources.join("fracture-relay"))
}

#[cfg(any(target_os = "windows", test))]
fn is_trusted_windows_dir(parent: &str) -> bool {
    let stripped = parent.strip_prefix(r"\\?\").unwrap_or(parent);
    let bytes = stripped.as_bytes();
    if bytes.len() < 4
        || !bytes[0].is_ascii_alphabetic()
        || bytes[1] != b':'
        || !matches!(bytes[2], b'\\' | b'/')
    {
        return false;
    }
    let rest = &stripped[3..];
    !rest.is_empty() && !rest.split(['\\', '/']).any(|segment| segment == "..")
}

#[cfg(any(target_os = "windows", test))]
pub(super) fn relay_executable_for_windows_service(executable: &Path) -> Option<PathBuf> {
    let raw = executable.to_str()?;
    let (parent, file_name) = raw.rsplit_once(['\\', '/'])?;
    if !file_name.eq_ignore_ascii_case("fracture-service.exe") || !is_trusted_windows_dir(parent) {
        return None;
    }
    let sep = if raw.contains('\\') { '\\' } else { '/' };
    Some(PathBuf::from(format!("{parent}{sep}fracture-relay.exe")))
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn relay_executable_for_linux_service(executable: &Path) -> Option<PathBuf> {
    if executable.file_name()?.to_str()? != "fracture-service" {
        return None;
    }
    let parent = executable.parent()?;
    if !parent
        .to_str()
        .is_some_and(|dir| LINUX_TRUSTED_RELAY_DIRS.contains(&dir))
    {
        return None;
    }
    Some(parent.join("fracture-relay"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_unsigned_service_resolves_privileged_relay_helper() {
        let resolved =
            relay_executable_for_macos_service(Path::new("/usr/local/bin/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from(
                "/Library/PrivilegedHelperTools/io.fracture.relay"
            ))
        );
    }

    #[test]
    fn macos_app_bundle_service_resolves_sibling_relay() {
        let resolved = relay_executable_for_macos_service(Path::new(
            "/Applications/Fracture.app/Contents/Resources/fracture-service",
        ));

        assert_eq!(
            resolved,
            Some(PathBuf::from(
                "/Applications/Fracture.app/Contents/Resources/fracture-relay"
            ))
        );
    }

    #[test]
    fn macos_relay_resolution_rejects_untrusted_tmp_path() {
        let resolved = relay_executable_for_macos_service(Path::new("/tmp/fracture-service"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn windows_relay_resolution_accepts_service_exe_case_insensitively() {
        let resolved = relay_executable_for_windows_service(Path::new(
            r"C:\Program Files\Fracture\bin\Fracture-Service.EXE",
        ));

        assert_eq!(
            resolved,
            Some(PathBuf::from(
                r"C:\Program Files\Fracture\bin\fracture-relay.exe"
            ))
        );
    }

    #[test]
    fn windows_relay_resolution_rejects_non_service_executable_name() {
        let resolved = relay_executable_for_windows_service(Path::new(
            r"C:\Program Files\Fracture\bin\other.exe",
        ));

        assert_eq!(resolved, None);
    }

    #[test]
    fn windows_relay_resolution_rejects_relative_path() {
        let resolved = relay_executable_for_windows_service(Path::new(r"bin\fracture-service.exe"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn linux_relay_resolution_accepts_systemd_install_directory() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/lib/fracture/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from("/usr/lib/fracture/fracture-relay"))
        );
    }

    #[test]
    fn linux_relay_resolution_accepts_usr_bin() {
        let resolved = relay_executable_for_linux_service(Path::new("/usr/bin/fracture-service"));

        assert_eq!(resolved, Some(PathBuf::from("/usr/bin/fracture-relay")));
    }

    #[test]
    fn linux_relay_resolution_accepts_usr_libexec_fracture() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/libexec/fracture/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from("/usr/libexec/fracture/fracture-relay"))
        );
    }

    #[test]
    fn linux_relay_resolution_accepts_usr_local_bin() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/local/bin/fracture-service"));

        assert_eq!(
            resolved,
            Some(PathBuf::from("/usr/local/bin/fracture-relay"))
        );
    }

    #[test]
    fn linux_relay_resolution_rejects_tmp_directory() {
        let resolved = relay_executable_for_linux_service(Path::new("/tmp/fracture-service"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn linux_relay_resolution_rejects_non_service_binary_name() {
        let resolved =
            relay_executable_for_linux_service(Path::new("/usr/lib/fracture/not-service"));

        assert_eq!(resolved, None);
    }

    #[test]
    fn filter_existing_relay_file_refreshes_when_sidecar_is_installed_later() {
        let dir = tempfile::tempdir().expect("tempdir");
        let relay_path = dir.path().join("fracture-relay");

        let before_install = filter_existing_relay_file(Some(relay_path.clone()));
        std::fs::write(&relay_path, b"relay-binary").expect("write relay placeholder");
        let after_install = filter_existing_relay_file(Some(relay_path.clone()));

        assert_eq!(before_install, None);
        assert_eq!(after_install, Some(relay_path));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn slow_blocking_relay_lookup_does_not_stall_independent_executor_task() {
        use std::time::Duration;

        use crate::actor::{
            desktop_relay_executable, set_test_relay_resolver, TEST_RELAY_RESOLVER_LOCK,
        };

        let _guard = TEST_RELAY_RESOLVER_LOCK.lock().await;
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let (release_tx, release_rx) = std::sync::mpsc::sync_channel::<()>(1);
        let expected = PathBuf::from("/usr/lib/fracture/fracture-relay");
        let returned = expected.clone();
        let _resolver_guard = set_test_relay_resolver(move || {
            let _ = started_tx.send(());
            release_rx
                .recv_timeout(Duration::from_millis(200))
                .ok()
                .map(|()| returned)
        });

        let lookup = tokio::spawn(desktop_relay_executable());
        let release = tokio::spawn(async move {
            let started = tokio::time::timeout(Duration::from_millis(200), started_rx)
                .await
                .is_ok();
            let _ = release_tx.send(());
            (started, 42u8)
        });
        let (resolved, independent) =
            tokio::time::timeout(Duration::from_millis(500), async move {
                tokio::join!(lookup, release)
            })
            .await
            .expect("blocking relay lookup must not stall current_thread executor");

        let (started, independent_val) = independent.expect("task joins");
        assert!(started, "test relay resolver hook must be invoked");
        assert_eq!(independent_val, 42);
        assert_eq!(resolved.expect("lookup task joins"), Some(expected));
    }
}
