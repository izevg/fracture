use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Error, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

use semver::Version;
use sha2::{Digest, Sha256};
use tempfile::TempDir;

use super::{Installation, Package, SignedManifest};
use crate::update::release::{MAX_METADATA_BYTES, MAX_SIGNATURE_BYTES};
use crate::update::PUBLIC_KEY;

const COMMAND: &str = "--apply-signed-fracture-package";
const INSTALL_PATH: &str = "/usr/bin/fracture";
const DEB_ARCHIVE_FIELDS: &str = "${Package}\\t${Version}\\t${Architecture}\\n";
const DEB_INSTALLED_FIELDS: &str = "${Package}\\t${Version}\\t${Architecture}\\t${Status}\\n";
const RPM_FIELDS: &str = "%{NAME}\\t%{VERSION}\\t%{ARCH}\\n";

pub(super) fn installed_format(path: &Path) -> Option<&'static str> {
    if path != Path::new(INSTALL_PATH) || !Path::new("/usr/bin/pkexec").is_file() {
        return None;
    }
    let metadata = fs::metadata(path).ok()?;
    if metadata.uid() != 0 || metadata.mode() & 0o022 != 0 {
        return None;
    }
    let build = env!("CARGO_PKG_VERSION");
    if package_owner(
        system("/usr/bin/dpkg-query").args(["--search", "--", INSTALL_PATH]),
        &format!("fracture: {INSTALL_PATH}"),
    )
    .is_ok()
        && package_owner(
            system("/usr/bin/dpkg-query").args([
                "--show",
                "--showformat",
                DEB_INSTALLED_FIELDS,
                "--",
                "fracture",
            ]),
            &format!("fracture\t{build}\tamd64\tinstall ok installed"),
        )
        .is_ok()
    {
        return Some("deb");
    }
    if package_owner(
        system("/usr/bin/rpm").args([
            "--noplugins",
            "--query",
            "--file",
            "--queryformat",
            RPM_FIELDS,
            "--",
            INSTALL_PATH,
        ]),
        &format!("fracture\t{build}\tx86_64"),
    )
    .is_ok()
    {
        return Some("rpm");
    }
    None
}

pub(super) fn request(
    installation: &Installation,
    dir: &TempDir,
    asset: &Path,
    manifest: &SignedManifest,
    version: &Version,
) -> io::Result<()> {
    let json = dir.path().join("manifest.json");
    let signature = dir.path().join("manifest.sig");
    fs::write(&json, &manifest.json)?;
    fs::write(&signature, &manifest.signature)?;
    let status = Command::new("/usr/bin/pkexec")
        .arg(&installation.target)
        .arg(COMMAND)
        .arg(version.to_string())
        .arg(asset)
        .arg(json)
        .arg(signature)
        .stdin(Stdio::null())
        .status()?;
    if status.success() {
        Ok(())
    } else if matches!(status.code(), Some(126 | 127)) {
        Err(Error::new(
            io::ErrorKind::PermissionDenied,
            format!("Polkit authorization exited {status}"),
        ))
    } else {
        Err(Error::other(format!("package update exited {status}")))
    }
}

pub(in crate::update) fn maybe_run_package_helper() -> Option<i32> {
    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(OsStr::new(COMMAND)) {
        return None;
    }
    let inputs: Vec<_> = args.take(5).collect();
    let result = if let [version, payload, json, signature] = inputs.as_slice() {
        version
            .to_str()
            .ok_or_else(|| Error::other("invalid version"))
            .and_then(|version| {
                install(
                    version,
                    Path::new(payload),
                    Path::new(json),
                    Path::new(signature),
                )
            })
    } else {
        Err(Error::other("invalid package update arguments"))
    };
    Some(match result {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("[fracture] Native update rejected: {error}");
            1
        }
    })
}

fn install(version: &str, source: &Path, json: &Path, signature: &Path) -> io::Result<()> {
    if unsafe { libc::geteuid() } != 0 {
        return Err(Error::other(
            "native package updates require administrator authorization",
        ));
    }
    let caller: u32 = std::env::var("PKEXEC_UID")
        .ok()
        .and_then(|uid| uid.parse().ok())
        .filter(|uid| *uid != 0)
        .ok_or_else(|| Error::other("missing original login user"))?;
    let root_exe = std::env::current_exe()?.canonicalize()?;
    let format =
        installed_format(&root_exe).ok_or_else(|| Error::other("no matching installed package"))?;
    let package = Package::for_target("linux", std::env::consts::ARCH, format)
        .ok_or_else(|| Error::other("unsupported native package format"))?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).expect("valid build version");
    let version = Version::parse(version).map_err(|_| Error::other("invalid release version"))?;
    if !version.cmp_precedence(&current).is_gt() {
        return Err(Error::other(
            "the update is older than the installed application",
        ));
    }

    let manifest = SignedManifest {
        json: user_bytes(json, caller, MAX_METADATA_BYTES)?,
        signature: user_bytes(signature, caller, MAX_SIGNATURE_BYTES)?,
    };
    let public_key =
        PUBLIC_KEY.ok_or_else(|| Error::other("no updater trust key in this installation"))?;
    let asset = manifest
        .asset(public_key, &version, package)
        .map_err(|_| Error::other("the release manifest failed validation"))?;

    // Copy caller-owned files into a root-owned private directory before package tools read
    // them. Unprivileged replacements of the original download cannot race validation.
    let root_tmp = tempfile::Builder::new()
        .prefix("fracture-package-")
        .tempdir_in("/var/tmp")?;
    let archive = root_tmp.path().join(&asset.name);
    let mut source = user_file(source, caller)?;
    let mut output = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&archive)?;
    let mut remaining = (&mut source).take(asset.size + 1);
    let mut size = 0u64;
    let mut sha = Sha256::new();
    let mut chunk = [0; 64 * 1024];
    loop {
        let read = remaining.read(&mut chunk)?;
        if read == 0 {
            break;
        }
        size += read as u64;
        sha.update(&chunk[..read]);
        output.write_all(&chunk[..read])?;
    }
    output.sync_all()?;
    drop(output);
    asset
        .validate(size, sha)
        .map_err(|_| Error::other("the package digest does not match"))?;

    match package {
        Package::LinuxDeb => {
            package_owner(
                system("/usr/bin/dpkg-deb")
                    .args(["--showformat", DEB_ARCHIVE_FIELDS, "--show", "--"])
                    .arg(&archive),
                &format!("fracture\t{version}\tamd64"),
            )?;
            // apt itself won't be able to use the private directory as _apt, but can apply
            // the trusted local file as root while handling any required dependencies.
            run(system("/usr/bin/apt-get")
                .args(["install", "--assume-yes", "--no-remove", "--"])
                .arg(&archive))
        }
        Package::LinuxRpm => {
            package_owner(
                system("/usr/bin/rpm")
                    .args([
                        "--noplugins",
                        "--query",
                        "--package",
                        "--queryformat",
                        RPM_FIELDS,
                        "--",
                    ])
                    .arg(&archive),
                &format!("fracture\t{version}\tx86_64"),
            )?;
            run(system("/usr/bin/rpm")
                .args(["--noplugins", "--upgrade", "--"])
                .arg(&archive))
        }
        _ => Err(Error::other("unsupported native package format")),
    }
}

fn user_file(path: &Path, caller: u32) -> io::Result<File> {
    // O_PATH pins an inode without opening a device or otherwise reading the input.
    let entry = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)?;
    let metadata = entry.metadata()?;
    if !metadata.is_file() || metadata.uid() != caller {
        return Err(Error::other(
            "update input is not a caller-owned regular file",
        ));
    }
    // Read from that verified inode, even if its name changed in the caller's directory.
    File::open(format!("/proc/self/fd/{}", entry.as_raw_fd()))
}

fn user_bytes(path: &Path, caller: u32, bound: usize) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    user_file(path, caller)?
        .take(bound as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > bound {
        return Err(Error::other("oversized update metadata"));
    }
    Ok(bytes)
}

fn system(path: &str) -> Command {
    let mut command = Command::new(path);
    command
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C")
        .env("DEBIAN_FRONTEND", "noninteractive")
        .stdin(Stdio::null());
    command
}

fn package_owner(command: &mut Command, expected: &str) -> io::Result<()> {
    let result = command.output()?;
    if result.status.success() && result.stdout.trim_ascii() == expected.as_bytes() {
        Ok(())
    } else {
        Err(Error::other("Fracture package identity does not match"))
    }
}

fn run(command: &mut Command) -> io::Result<()> {
    let status = command.status()?;
    if status.success() {
        Ok(())
    } else {
        Err(Error::other(format!(
            "native package manager exited {status}"
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn elevated_reader_accepts_only_caller_owned_pinned_regular_files() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("test");
        let alias = directory.path().join("link");
        let other = directory.path().join("replacement");
        fs::write(&file, b"original").unwrap();
        symlink(&file, &alias).unwrap();
        fs::write(&other, b"replacement").unwrap();
        let owner = fs::metadata(&file).unwrap().uid();

        let mut pinned = user_file(&file, owner).unwrap();
        fs::rename(other, &file).unwrap();
        let mut content = Vec::new();
        pinned.read_to_end(&mut content).unwrap();

        assert_eq!(content, b"original");
        assert!(user_file(&alias, owner).is_err());
        assert!(user_file(directory.path(), owner).is_err());
        assert!(user_file(&file, owner.wrapping_add(1)).is_err());
    }
}
