use std::ffi::CString;
use std::fs::{self, File};
use std::io::{self, Error};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use semver::Version;
use tempfile::TempDir;

use super::{Asset, Download, Installation, Package, SignedManifest};

const APP: &str = "Fracture.app";
const IDENTIFIER: &str = "io.fracture.client";

pub(super) fn detect() -> Option<Installation> {
    let executable = std::env::current_exe().ok()?.canonicalize().ok()?;
    let bundle = executable.ancestors().nth(3)?;
    let parent = bundle.parent()?;
    // A mounted DMG and App Translocation are read-only. Offer installation only on an
    // installation volume where the current user can stage and rename the bundle.
    let parent_path = CString::new(parent.as_os_str().as_bytes()).ok()?;
    let writable = unsafe { libc::access(parent_path.as_ptr(), libc::W_OK) } == 0;
    let package = Package::for_target("macos", std::env::consts::ARCH, "dmg")?;
    if bundle.file_name()? != APP || !writable || !executable.ends_with("Contents/MacOS/fracture") {
        return None;
    }
    Some(Installation {
        package,
        target: bundle.to_owned(),
    })
}

pub(super) fn check_package(path: &Path, version: &Version) -> io::Result<()> {
    let image = MountedImage::attach(path)?;
    validate_bundle(&image.bundle()?, version)
}

pub(super) fn apply(
    installation: &Installation,
    _download_dir: &TempDir,
    path: &Path,
    _manifest: &SignedManifest,
    version: &Version,
    _asset: &Asset,
) -> io::Result<Download> {
    let target = &installation.target;
    let parent = target
        .parent()
        .ok_or_else(|| Error::other("application has no parent directory"))?;
    let executable = target.join("Contents/MacOS/fracture");
    let lock = File::open(&executable)?;
    lock.try_lock()?;
    let original = lock.metadata()?;
    let staged = tempfile::Builder::new()
        .prefix(".fracture-update-")
        .tempdir_in(parent)?;
    let replacement = staged.path().join(APP);
    let image = MountedImage::attach(path)?;
    checked(
        Command::new("/usr/bin/ditto")
            .arg("--qtn")
            .arg(image.bundle()?)
            .arg(&replacement),
    )?;
    validate_bundle(&replacement, version)?;
    drop(image);

    let current = fs::symlink_metadata(&executable)?;
    if !current.is_file() || current.ino() != original.ino() || current.dev() != original.dev() {
        return Err(Error::other(
            "the installed Fracture executable changed during the update",
        ));
    }
    replace_and_launch(target, staged, launch_bundle)?;
    Ok(Download::Remove)
}

fn replace_and_launch(
    target: &Path,
    staged: TempDir,
    launch: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let replacement = staged.path().join(APP);
    swap(target, &replacement)?;
    if let Err(error) = launch(target) {
        // Preserve the old bundle on the installation volume if the rollback itself fails.
        if let Err(rollback) = swap(target, &replacement) {
            let backup = staged.keep();
            log::error!(
                "[fracture] Cannot restore the previous bundle at {}: {rollback}",
                backup.display()
            );
        }
        return Err(error);
    }
    Ok(())
}

fn launch_bundle(bundle: &Path) -> io::Result<()> {
    // LaunchServices and Gatekeeper make the normal launch decision for this bundle.
    let result = Command::new("/usr/bin/open")
        .args(["-n", "-a"])
        .arg(bundle)
        .output()?;
    if result.status.success() {
        return Ok(());
    }
    Err(Error::new(
        io::ErrorKind::PermissionDenied,
        format!(
            "macOS refused to launch Fracture ({}): {}",
            result.status,
            String::from_utf8_lossy(&result.stderr).trim()
        ),
    ))
}

fn validate_bundle(bundle: &Path, version: &Version) -> io::Result<()> {
    let info = bundle.join("Contents/Info.plist");
    for (property, expected) in [
        ("CFBundleIdentifier", IDENTIFIER.to_owned()),
        ("CFBundleShortVersionString", version.to_string()),
        ("CFBundleExecutable", "fracture".to_owned()),
    ] {
        let output = Command::new("/usr/bin/plutil")
            .args(["-extract", property, "raw", "-o", "-"])
            .arg(&info)
            .output()?;
        if !output.status.success() || output.stdout.trim_ascii() != expected.as_bytes() {
            return Err(Error::other(format!("invalid application {property}")));
        }
    }
    checked(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(bundle),
    )
}

fn swap(first: &Path, second: &Path) -> io::Result<()> {
    let first = CString::new(first.as_os_str().as_bytes())?;
    let second = CString::new(second.as_os_str().as_bytes())?;
    // SAFETY: both arguments are validated NUL-terminated paths and only live for this call.
    let result = unsafe {
        libc::renameatx_np(
            libc::AT_FDCWD,
            first.as_ptr(),
            libc::AT_FDCWD,
            second.as_ptr(),
            libc::RENAME_SWAP,
        )
    };
    if result == 0 {
        Ok(())
    } else {
        Err(Error::last_os_error())
    }
}

struct MountedImage {
    mount: TempDir,
}

impl MountedImage {
    fn attach(path: &Path) -> io::Result<Self> {
        let mount = tempfile::tempdir()?;
        let mounted = Self { mount };
        checked(
            Command::new("/usr/bin/hdiutil")
                .args([
                    "attach",
                    "-readonly",
                    "-nobrowse",
                    "-noautoopen",
                    "-mountpoint",
                ])
                .arg(mounted.mount.path())
                .arg(path),
        )?;
        Ok(mounted)
    }

    fn bundle(&self) -> io::Result<PathBuf> {
        let bundle = self.mount.path().join(APP);
        if !fs::symlink_metadata(&bundle)?.is_dir() {
            return Err(Error::other("missing Fracture bundle"));
        }
        Ok(bundle)
    }
}

impl Drop for MountedImage {
    fn drop(&mut self) {
        if let Err(error) = checked(
            Command::new("/usr/bin/hdiutil")
                .arg("detach")
                .arg(self.mount.path()),
        ) {
            log::warn!("[fracture] Cannot detach the update disk image: {error}");
        }
    }
}

fn checked(command: &mut Command) -> io::Result<()> {
    let result = command.output()?;
    if result.status.success() {
        return Ok(());
    }
    let program = PathBuf::from(command.get_program());
    Err(Error::other(format!(
        "{} exited {}",
        program.display(),
        result.status
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_replacement_can_atomically_swap_back_on_the_same_volume() {
        let parent = tempfile::tempdir().unwrap();
        let installed = parent.path().join("Fracture.app");
        let replacement = parent.path().join("replacement.app");
        fs::create_dir(&installed).unwrap();
        fs::create_dir(&replacement).unwrap();
        fs::write(installed.join("marker"), b"old").unwrap();
        fs::write(replacement.join("marker"), b"new").unwrap();

        swap(&installed, &replacement).unwrap();
        let installed_after_update = fs::read(installed.join("marker")).unwrap();
        swap(&installed, &replacement).unwrap();
        let installed_after_rollback = fs::read(installed.join("marker")).unwrap();

        assert_eq!(installed_after_update, b"new");
        assert_eq!(installed_after_rollback, b"old");
    }
    #[test]
    fn native_launch_refusal_restores_the_old_bundle() {
        let parent = tempfile::tempdir().unwrap();
        let installed = parent.path().join(APP);
        let staged = tempfile::tempdir_in(parent.path()).unwrap();
        let replacement = staged.path().join(APP);
        fs::create_dir(&installed).unwrap();
        fs::create_dir(&replacement).unwrap();
        fs::write(installed.join("marker"), b"old").unwrap();
        fs::write(replacement.join("marker"), b"new").unwrap();

        let error = replace_and_launch(&installed, staged, |path| {
            assert_eq!(fs::read(path.join("marker")).unwrap(), b"new");
            Err(Error::new(
                io::ErrorKind::PermissionDenied,
                "launch refused",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(installed.join("marker")).unwrap(), b"old");
        assert!(!replacement.exists());
    }
}
