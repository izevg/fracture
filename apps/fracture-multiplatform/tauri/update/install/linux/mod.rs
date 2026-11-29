mod appimage;
mod packages;

use std::io;
use std::path::Path;
use std::process::Command;

use semver::Version;
use tempfile::TempDir;

use super::{Asset, Download, Installation, Package, SignedManifest};
pub(in crate::update) use packages::maybe_run_package_helper;

pub(super) fn detect() -> Option<Installation> {
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    if let Some(target) = appimage::installed(&executable) {
        let package = Package::for_target("linux", std::env::consts::ARCH, "appimage")?;
        return Some(Installation { package, target });
    }
    let format = packages::installed_format(&executable)?;
    let package = Package::for_target("linux", std::env::consts::ARCH, format)?;
    Some(Installation {
        package,
        target: executable,
    })
}

pub(super) fn apply(
    installation: &Installation,
    dir: &TempDir,
    path: &Path,
    manifest: &SignedManifest,
    version: &Version,
    _asset: &Asset,
) -> io::Result<Download> {
    match installation.package {
        Package::LinuxAppImage => appimage::replace(&installation.target, path)?,
        Package::LinuxDeb | Package::LinuxRpm => {
            packages::request(installation, dir, path, manifest, version)?;
            Command::new(&installation.target)
                .env_remove("APPIMAGE")
                .env_remove("APPDIR")
                .spawn()?;
        }
        _ => return Err(io::Error::other("unsupported Linux package")),
    }
    Ok(Download::Remove)
}
