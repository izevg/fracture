use std::io;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use semver::Version;
use tempfile::TempDir;

use super::{Asset, Download, Installation, Package, SignedManifest};

const CREATE_NO_WINDOW: u32 = 0x08000000;
const INSTALL_SCRIPT: &str = include_str!("windows/install.ps1");

pub(super) fn detect() -> Option<Installation> {
    let package = Package::for_target("windows", std::env::consts::ARCH, "exe")?;
    // Keep the normal Win32 path that ShellExecute accepts. Canonicalization
    // would add a verbatim path prefix on Windows.
    let target = std::env::current_exe().ok()?;
    let bin_dir = target.parent()?.join("bin");
    if target.file_name()? != "fracture.exe" || !bin_dir.join("fracture-service.exe").is_file() {
        return None;
    }
    Some(Installation { package, target })
}

pub(super) fn apply(
    installation: &Installation,
    _: &TempDir,
    path: &Path,
    _: &SignedManifest,
    _: &Version,
    asset: &Asset,
) -> io::Result<Download> {
    // The worker remains under the current user. Only the verified installer
    // uses the native elevation prompt. The worker reopens the tray after MSI exits.
    let system = std::env::var_os("SystemRoot")
        .map(PathBuf::from)
        .ok_or_else(|| io::Error::other("Windows system directory unavailable"))?
        .join("System32");
    let powershell = system.join("WindowsPowerShell/v1.0/powershell.exe");
    Command::new(powershell)
        .current_dir(system)
        .creation_flags(CREATE_NO_WINDOW)
        .args(["-NoProfile", "-NonInteractive", "-Command", INSTALL_SCRIPT])
        .env("FRACTURE_UPDATE_PID", std::process::id().to_string())
        .env("FRACTURE_UPDATE_TRAY", &installation.target)
        .env("FRACTURE_UPDATE_PACKAGE", path)
        .env("FRACTURE_UPDATE_DIGEST", asset.sha256_hex())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(Download::Keep)
}
