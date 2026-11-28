use std::path::{Path, PathBuf};

use proxy_core::update::DesktopUpdateError as Error;
use semver::Version;
use tempfile::TempDir;

use super::release::{Package, SignedManifest};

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

pub(super) fn apply(
    installation: &Installation,
    dir: TempDir,
    path: &Path,
    manifest: &SignedManifest,
    version: &Version,
) -> Result<(), Error> {
    if detect().as_ref() != Some(installation) {
        return Err(Error::ReleaseChanged);
    }
    platform::apply(installation, dir, path, manifest, version).map_err(|error| {
        log::warn!("[fracture] Desktop update installation failed: {error}");
        Error::InstallFailed
    })
}
