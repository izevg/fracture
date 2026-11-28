use std::io;
use std::path::Path;

use semver::Version;
use tempfile::TempDir;

use super::{Installation, Package, SignedManifest};

pub(super) fn detect() -> Option<Installation> {
    let package = Package::for_target("windows", std::env::consts::ARCH, "exe")?;
    let target = std::env::current_exe().ok()?.canonicalize().ok()?;
    let bin_dir = target.parent()?.join("bin");
    if target.file_name()? != "fracture.exe" || !bin_dir.join("fracture-service.exe").is_file() {
        return None;
    }
    Some(Installation { package, target })
}

pub(super) fn apply(
    _: &Installation,
    dir: TempDir,
    path: &Path,
    _: &SignedManifest,
    _: &Version,
) -> io::Result<()> {
    // ShellExecute runs the verified native installer with its normal interactive UAC/MSI
    // flow. Leave its private download available to the bootstrapper after this app exits.
    open::that_detached(path)?;
    let _ = dir.keep();
    Ok(())
}
