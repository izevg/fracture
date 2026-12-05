use std::path::{Path, PathBuf};

use proxy_core::update::DesktopUpdateError as Error;
use semver::Version;
use tempfile::TempDir;

use super::release::{Asset, Package, SignedManifest};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "linux")]
pub(super) use linux::maybe_run_package_helper;

#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Installation {
    pub(super) package: Package,
    target: PathBuf,
}

impl Installation {
    pub(super) fn package(&self) -> Package {
        self.package
    }
}

pub(super) fn detect() -> Option<Installation> {
    platform::detect()
}

pub(super) enum Download {
    #[cfg_attr(target_os = "windows", allow(dead_code))]
    Remove,
    #[cfg_attr(not(target_os = "windows"), allow(dead_code))]
    Keep,
}

pub(super) fn check_target(installation: &Installation) -> Result<(), Error> {
    if detect().as_ref() != Some(installation) {
        return Err(Error::ReleaseChanged);
    }
    Ok(())
}

#[cfg(target_os = "macos")]
pub(super) fn check_package(path: &Path, version: &Version) -> Result<(), Error> {
    macos::check_package(path, version).map_err(install_error)
}

#[cfg(not(target_os = "macos"))]
pub(super) fn check_package(_: &Path, _: &Version) -> Result<(), Error> {
    Ok(())
}

pub(super) fn apply(
    installation: &Installation,
    dir: &TempDir,
    path: &Path,
    manifest: &SignedManifest,
    version: &Version,
    asset: &Asset,
) -> Result<Download, Error> {
    check_target(installation)?;
    platform::apply(installation, dir, path, manifest, version, asset).map_err(install_error)
}

fn install_error(error: std::io::Error) -> Error {
    log::warn!("[fracture] Desktop update installation failed: {error}");
    Error::InstallFailed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_permission_denial_uses_the_desktop_install_error() {
        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert_eq!(install_error(denied), Error::InstallFailed);
    }
}
