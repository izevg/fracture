use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use base64::{engine::general_purpose::STANDARD, Engine};
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use proxy_core::update::{DesktopUpdate, DesktopUpdateError as Error};

pub(super) const GITHUB_REPOSITORY: &str = "izevg/fracture";
pub(super) const MANIFEST_NAME: &str = "fracture-updates.json";
pub(super) const SIGNATURE_NAME: &str = "fracture-updates.json.sig";
pub(super) const MAX_METADATA_BYTES: usize = 512 * 1024;
pub(super) const MAX_SIGNATURE_BYTES: usize = 4096;
const MAX_NOTES_BYTES: usize = 64 * 1024;
const MAX_ASSET_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Package {
    MacosDmg,
    WindowsExe,
    LinuxDeb,
    LinuxRpm,
    LinuxAppImage,
    AndroidArm64Apk,
    AndroidArmv7Apk,
}

impl Package {
    pub(super) fn for_target(os: &str, arch: &str, format: &str) -> Option<Self> {
        match (os, arch, format) {
            ("macos", "aarch64", "dmg") => Some(Self::MacosDmg),
            ("windows", "x86_64", "exe") => Some(Self::WindowsExe),
            ("linux", "x86_64", "deb") => Some(Self::LinuxDeb),
            ("linux", "x86_64", "rpm") => Some(Self::LinuxRpm),
            ("linux", "x86_64", "appimage") => Some(Self::LinuxAppImage),
            ("android", "aarch64", "apk") => Some(Self::AndroidArm64Apk),
            ("android", "arm", "apk") => Some(Self::AndroidArmv7Apk),
            _ => None,
        }
    }

    fn manifest_key(self) -> &'static str {
        match self {
            Self::MacosDmg => "macos-arm64-dmg",
            Self::WindowsExe => "windows-x64-exe",
            Self::LinuxDeb => "linux-x64-deb",
            Self::LinuxRpm => "linux-x64-rpm",
            Self::LinuxAppImage => "linux-x64-appimage",
            Self::AndroidArm64Apk => "android-arm64-apk",
            Self::AndroidArmv7Apk => "android-armv7-apk",
        }
    }

    fn filename(self, version: &Version) -> String {
        let suffix = match self {
            Self::MacosDmg => "macos-arm64.dmg",
            Self::WindowsExe => "windows-x64.exe",
            Self::LinuxDeb => "linux-amd64.deb",
            Self::LinuxRpm => "linux-amd64.rpm",
            Self::LinuxAppImage => "linux-amd64.AppImage",
            Self::AndroidArm64Apk => "android-arm64.apk",
            Self::AndroidArmv7Apk => "android-armv7.apk",
        };
        format!("fracture-{version}-{suffix}")
    }
}

#[derive(Deserialize)]
pub(super) struct GithubRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    body: Option<String>,
}

#[derive(Clone, Debug)]
pub(super) struct Release {
    version: Version,
    notes: String,
}

impl GithubRelease {
    pub(super) fn newer_than(self, installed: &Version) -> Result<Option<Release>, Error> {
        if self.draft || self.prerelease {
            return Err(Error::InvalidRelease);
        }
        let version = self
            .tag_name
            .strip_prefix('v')
            .ok_or(Error::InvalidRelease)
            .and_then(stable_version)?;
        let mut notes = self.body.unwrap_or_default();
        notes.truncate(notes.floor_char_boundary(MAX_NOTES_BYTES));
        Ok(version
            .cmp_precedence(installed)
            .is_gt()
            .then_some(Release { version, notes }))
    }
}

fn stable_version(value: &str) -> Result<Version, Error> {
    let version = Version::parse(value).map_err(|_| Error::InvalidRelease)?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return Err(Error::InvalidRelease);
    }
    Ok(version)
}

impl Release {
    pub(super) fn version(&self) -> &Version {
        &self.version
    }

    pub(super) fn view(
        &self,
        can_install: bool,
        staged: bool,
        asset: Option<&Asset>,
        installer_source: Option<&str>,
    ) -> DesktopUpdate {
        DesktopUpdate::Available {
            version: self.version.to_string(),
            notes: self.notes.clone(),
            can_install,
            staged,
            download_size_bytes: asset.map(|asset| asset.size),
            build_number: None,
            xray_version: asset.and_then(|asset| asset.xray_version.clone()),
            installer_source: installer_source.map(str::to_owned),
        }
    }

    pub(super) fn asset_url(&self, name: &str) -> String {
        format!(
            "https://github.com/{GITHUB_REPOSITORY}/releases/download/v{}/{name}",
            self.version
        )
    }
}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    xray_version: Option<String>,
    assets: BTreeMap<String, ManifestEntry>,
}

#[derive(Deserialize)]
struct ManifestEntry {
    name: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Asset {
    pub(super) name: String,
    pub(super) size: u64,
    xray_version: Option<String>,
    digest: [u8; 32],
}

impl Asset {
    #[cfg(target_os = "windows")]
    pub(super) fn sha256_hex(&self) -> String {
        self.digest
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    pub(super) fn verify_file(&self, path: &Path) -> Result<(), Error> {
        let file = File::open(path).map_err(|_| Error::InvalidAsset)?;
        let mut input = file.take(self.size + 1);
        let mut digest = Sha256::new();
        let mut size = 0;
        let mut buffer = [0; 64 * 1024];
        loop {
            match input.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    digest.update(&buffer[..count]);
                    size += count as u64;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(Error::InvalidAsset),
            }
        }
        self.validate(size, digest)
    }

    pub(super) fn validate(&self, size: u64, hasher: Sha256) -> Result<(), Error> {
        let digest: [u8; 32] = hasher.finalize().into();
        if size != self.size || digest != self.digest {
            return Err(Error::InvalidAsset);
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(super) struct SignedManifest {
    pub(super) json: Vec<u8>,
    pub(super) signature: Vec<u8>,
}

impl SignedManifest {
    pub(super) fn asset(
        &self,
        pub_key: &str,
        release: &Version,
        package: Package,
    ) -> Result<Asset, Error> {
        let key_bytes = decode_signature_text(pub_key.as_bytes())?;
        let key = PublicKey::decode(&key_bytes).map_err(|_| Error::InvalidSignature)?;
        let signature_bytes = decode_signature_text(&self.signature)?;
        let signature = Signature::decode(&signature_bytes).map_err(|_| Error::InvalidSignature)?;
        key.verify(&self.json, &signature, false)
            .map_err(|_| Error::InvalidSignature)?;

        let manifest: Manifest =
            serde_json::from_slice(&self.json).map_err(|_| Error::InvalidRelease)?;
        if &stable_version(&manifest.version)? != release {
            return Err(Error::InvalidRelease);
        }
        let entry = manifest
            .assets
            .get(package.manifest_key())
            .ok_or(Error::InvalidAsset)?;
        if entry.name != package.filename(release) || !(1..=MAX_ASSET_BYTES).contains(&entry.size) {
            return Err(Error::InvalidAsset);
        }
        Ok(Asset {
            name: entry.name.clone(),
            size: entry.size,
            xray_version: manifest.xray_version,
            digest: decode_sha256(&entry.sha256).ok_or(Error::InvalidAsset)?,
        })
    }
}

fn decode_signature_text(input: &[u8]) -> Result<String, Error> {
    let input = std::str::from_utf8(input).map_err(|_| Error::InvalidSignature)?;
    let decoded = STANDARD
        .decode(input.trim())
        .map_err(|_| Error::InvalidSignature)?;
    String::from_utf8(decoded).map_err(|_| Error::InvalidSignature)
}

fn decode_sha256(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut digest = [0; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(digest)
}

#[cfg(test)]
mod tests;
