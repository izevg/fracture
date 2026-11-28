use std::fs::{self, File};
use std::io::{self, Read};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;

pub(super) fn installed(executable: &Path) -> Option<PathBuf> {
    let mount = PathBuf::from(std::env::var_os("APPDIR")?);
    if !mount.is_absolute()
        || !mount.file_name()?.to_str()?.starts_with(".mount_")
        || !executable.starts_with(mount.canonicalize().ok()?)
    {
        return None;
    }
    let path = PathBuf::from(std::env::var_os("APPIMAGE")?);
    let metadata = fs::symlink_metadata(&path).ok()?;
    if !path.is_absolute()
        || !metadata.is_file()
        || metadata.mode() & 0o111 == 0
        || metadata.uid() != unsafe { libc::geteuid() }
        || !is_appimage(&mut File::open(&path).ok()?).ok()?
    {
        return None;
    }
    path.canonicalize().ok()
}

pub(super) fn replace(dest: &Path, downloaded: &Path) -> io::Result<()> {
    let parent = dest
        .parent()
        .ok_or_else(|| io::Error::other("no AppImage directory"))?;
    let old = File::open(dest)?;
    old.try_lock()?;
    let original = old.metadata()?;
    let mut update = File::open(downloaded)?;
    if !is_appimage(&mut update)? {
        return Err(io::Error::other("downloaded file is not an AppImage"));
    }
    let staged = tempfile::Builder::new()
        .prefix(".fracture-update-")
        .tempdir_in(parent)?;
    let replacement = staged.path().join("Fracture.AppImage");
    fs::copy(downloaded, &replacement)?;
    // Do not transfer set-id or other special bits from the previous executable.
    fs::set_permissions(
        &replacement,
        fs::Permissions::from_mode(original.mode() & 0o777),
    )?;
    File::open(&replacement)?.sync_all()?;
    let current = fs::symlink_metadata(dest)?;
    if !current.is_file() || current.ino() != original.ino() || current.dev() != original.dev() {
        return Err(io::Error::other(
            "the installed AppImage changed during the update",
        ));
    }

    let backup = staged.path().join("previous.AppImage");
    fs::hard_link(dest, &backup)?;
    fs::rename(&replacement, dest)?;
    let restart = Command::new(dest)
        .env_remove("APPIMAGE")
        .env_remove("APPDIR")
        .env_remove("OWD")
        .spawn();
    if let Err(error) = restart {
        if let Err(rollback) = fs::rename(&backup, dest) {
            let saved = staged.keep();
            log::error!(
                "[fracture] Cannot restore the previous AppImage at {}: {rollback}",
                saved.display()
            );
        }
        return Err(error);
    }
    Ok(())
}

fn is_appimage(source: &mut File) -> io::Result<bool> {
    let mut header = [0; 11];
    source.read_exact(&mut header)?;
    Ok(header.starts_with(b"\x7fELF") && header.ends_with(b"AI\x02"))
}
