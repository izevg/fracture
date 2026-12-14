//! Trusted platform-specific resolution of the `fracture-relay` sidecar binary.
//!
//! Async callers always run resolution on a blocking worker via
//! [`resolve_relay_executable_async`] so `current_exe()` and Windows/Linux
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

pub(super) async fn resolve_relay_executable_with<F>(resolve: F) -> Option<PathBuf>
where
    F: FnOnce() -> Option<PathBuf> + Send + 'static,
{
    tokio::task::spawn_blocking(resolve).await.ok().flatten()
}

pub(super) async fn resolve_relay_executable_async() -> Option<PathBuf> {
    resolve_relay_executable_with(resolve_relay_executable_sync).await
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
