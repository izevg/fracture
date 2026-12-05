use super::*;

fn manifest() -> SignedManifest {
    // Produced by Tauri's signer from a one-off test key. The private key was discarded.
    SignedManifest {
        json: include_bytes!("fixtures/manifest.json").to_vec(),
        signature: include_bytes!("fixtures/manifest.json.sig").to_vec(),
    }
}

const KEY: &str = include_str!("fixtures/test-public-key");

#[test]
fn android_sideload_updates_choose_the_package_for_each_arm_abi() {
    let version = Version::new(1, 3, 1);
    for (arch, key, filename) in [
        (
            "aarch64",
            "android-arm64-apk",
            "fracture-1.3.1-android-arm64.apk",
        ),
        (
            "arm",
            "android-armv7-apk",
            "fracture-1.3.1-android-armv7.apk",
        ),
    ] {
        let package = Package::for_target("android", arch, "apk").unwrap();
        assert_eq!(package.manifest_key(), key);
        assert_eq!(package.filename(&version), filename);
    }
}

#[test]
fn signed_release_binds_package_name_size_and_digest() {
    let manifest = manifest();
    let version = Version::new(2, 0, 0);

    let asset = manifest.asset(KEY, &version, Package::MacosDmg).unwrap();

    assert_eq!(asset.name, "fracture-2.0.0-macos-arm64.dmg");
    assert_eq!(asset.validate(3, Sha256::new_with_prefix(b"abc")), Ok(()));
    assert_eq!(
        asset.validate(3, Sha256::new_with_prefix(b"bad")),
        Err(Error::InvalidAsset)
    );
    assert_eq!(
        asset.validate(4, Sha256::new_with_prefix(b"abc")),
        Err(Error::InvalidAsset)
    );
}

#[test]
fn staged_package_is_revalidated_before_installing() {
    let dir = tempfile::tempdir().unwrap();
    let asset = manifest()
        .asset(KEY, &Version::new(2, 0, 0), Package::MacosDmg)
        .unwrap();
    let path = dir.path().join(&asset.name);
    std::fs::write(&path, b"abc").unwrap();

    assert_eq!(asset.verify_file(&path), Ok(()));
    std::fs::write(&path, b"abcd").unwrap();
    assert_eq!(asset.verify_file(&path), Err(Error::InvalidAsset));
}

#[test]
fn staged_package_verification_hashes_each_chunk() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("archive");
    let mut bytes = vec![1; 65_537];
    let asset = Asset {
        name: "archive".to_owned(),
        size: bytes.len() as u64,
        xray_version: None,
        digest: Sha256::digest(&bytes).into(),
    };
    std::fs::write(&path, &bytes).unwrap();

    assert_eq!(asset.verify_file(&path), Ok(()));
    bytes[65_536] = 0;
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(asset.verify_file(&path), Err(Error::InvalidAsset));
}

#[test]
fn tampered_metadata_wrong_platform_and_replayed_signature_are_rejected() {
    let manifest = manifest();
    let version = Version::new(2, 0, 0);
    let replay = Version::new(2, 0, 1);
    let mut tampered = manifest.clone();
    tampered.json.push(b' ');

    assert_eq!(
        tampered
            .asset(KEY, &version, Package::MacosDmg)
            .unwrap_err(),
        Error::InvalidSignature
    );
    assert_eq!(
        manifest
            .asset(KEY, &version, Package::WindowsExe)
            .unwrap_err(),
        Error::InvalidAsset
    );
    assert_eq!(
        manifest.asset(KEY, &replay, Package::MacosDmg).unwrap_err(),
        Error::InvalidRelease
    );
}

#[test]
fn available_release_must_be_stable_and_newer_than_installed() {
    let installed = Version::parse("2.0.0-rc.1").unwrap();
    let github = |tag: &str, draft: bool, prerelease: bool| GithubRelease {
        tag_name: tag.to_string(),
        draft,
        prerelease,
        body: None,
    };

    let newer = github("v2.0.0", false, false)
        .newer_than(&installed)
        .unwrap()
        .unwrap();
    assert_eq!(newer.version(), &Version::new(2, 0, 0));
    assert!(github("v1.10.0", false, false)
        .newer_than(&installed)
        .unwrap()
        .is_none());

    for (tag, draft, prerelease) in [
        ("v2.0.0-rc.2", false, true),
        ("v2.0.0-rc.2", false, false),
        ("v2.0.0", true, false),
        ("v2.0.0+build.1", false, false),
        ("v2.0.0/filename", false, false),
    ] {
        assert_eq!(
            github(tag, draft, prerelease)
                .newer_than(&installed)
                .unwrap_err(),
            Error::InvalidRelease
        );
    }
}

#[test]
fn changelog_is_bounded_at_a_utf8_boundary() {
    let github = GithubRelease {
        tag_name: "v2.0.0".into(),
        draft: false,
        prerelease: false,
        body: Some(format!("{}é", "x".repeat(MAX_NOTES_BYTES - 1))),
    };

    let release = github.newer_than(&Version::new(1, 0, 0)).unwrap().unwrap();

    assert_eq!(release.notes.len(), MAX_NOTES_BYTES - 1);
}
