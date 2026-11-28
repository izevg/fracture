//! Deterministic paths for built Xray binaries under `target/xray/<triple>/`.

use std::path::{Path, PathBuf};

/// Host-appropriate Xray executable filename (`xray` or `xray.exe`).
pub fn xray_binary_name() -> &'static str {
    if cfg!(target_os = "windows") {
        "xray.exe"
    } else {
        "xray"
    }
}

/// Directory where a built Xray binary for `triple` is stored: `base/target/xray/<triple>/`.
pub fn artifact_dir_for_triple(base: &Path, triple: &str) -> PathBuf {
    base.join("target").join("xray").join(triple)
}

/// Full path to the Xray binary for `triple`.
pub fn artifact_path_for_triple(base: &Path, triple: &str) -> PathBuf {
    artifact_dir_for_triple(base, triple).join(xray_binary_name_for_triple(triple))
}

/// Compile-time Rust target triple for the host (e.g. `aarch64-apple-darwin`).
pub fn host_target_triple() -> &'static str {
    #[cfg(all(target_arch = "aarch64", target_os = "macos"))]
    {
        "aarch64-apple-darwin"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "macos"))]
    {
        "x86_64-apple-darwin"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"))]
    {
        "x86_64-pc-windows-msvc"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "windows", target_env = "msvc"))]
    {
        "aarch64-pc-windows-msvc"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"))]
    {
        "x86_64-unknown-linux-gnu"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "linux", target_env = "gnu"))]
    {
        "aarch64-unknown-linux-gnu"
    }
    #[cfg(all(target_arch = "aarch64", target_os = "android"))]
    {
        "aarch64-linux-android"
    }
    #[cfg(all(target_arch = "arm", target_os = "android"))]
    {
        "armv7-linux-androideabi"
    }
    #[cfg(all(target_arch = "x86", target_os = "android"))]
    {
        "i686-linux-android"
    }
    #[cfg(all(target_arch = "x86_64", target_os = "android"))]
    {
        "x86_64-linux-android"
    }
    #[cfg(not(any(
        all(target_arch = "aarch64", target_os = "macos"),
        all(target_arch = "x86_64", target_os = "macos"),
        all(target_arch = "x86_64", target_os = "windows", target_env = "msvc"),
        all(target_arch = "aarch64", target_os = "windows", target_env = "msvc"),
        all(target_arch = "x86_64", target_os = "linux", target_env = "gnu"),
        all(target_arch = "aarch64", target_os = "linux", target_env = "gnu"),
        all(target_arch = "aarch64", target_os = "android"),
        all(target_arch = "arm", target_os = "android"),
        all(target_arch = "x86", target_os = "android"),
        all(target_arch = "x86_64", target_os = "android"),
    )))]
    compile_error!("unsupported host target triple");
}

fn xray_binary_name_for_triple(triple: &str) -> &'static str {
    if triple.contains("windows") {
        "xray.exe"
    } else {
        "xray"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xray_binary_name_matches_host_os() {
        let name = xray_binary_name();
        if cfg!(target_os = "windows") {
            assert_eq!(name, "xray.exe");
        } else {
            assert_eq!(name, "xray");
        }
    }

    #[test]
    fn artifact_dir_for_triple_joins_expected_segments() {
        let base = Path::new("/workspace");
        let dir = artifact_dir_for_triple(base, "aarch64-apple-darwin");
        assert_eq!(
            dir,
            Path::new("/workspace/target/xray/aarch64-apple-darwin")
        );
    }

    #[test]
    fn artifact_path_for_triple_uses_unix_binary_name() {
        let base = Path::new("/workspace");
        let path = artifact_path_for_triple(base, "x86_64-apple-darwin");
        assert_eq!(
            path,
            Path::new("/workspace/target/xray/x86_64-apple-darwin/xray")
        );
    }

    #[test]
    fn artifact_path_for_triple_uses_windows_binary_name() {
        let base = Path::new("/workspace");
        let path = artifact_path_for_triple(base, "x86_64-pc-windows-msvc");
        assert_eq!(
            path,
            Path::new("/workspace/target/xray/x86_64-pc-windows-msvc/xray.exe")
        );
    }

    #[test]
    fn host_target_triple_matches_host_cfg() {
        let triple = host_target_triple();
        if cfg!(all(target_arch = "aarch64", target_os = "macos")) {
            assert_eq!(triple, "aarch64-apple-darwin");
        } else if cfg!(all(target_arch = "x86_64", target_os = "macos")) {
            assert_eq!(triple, "x86_64-apple-darwin");
        } else if cfg!(all(
            target_arch = "x86_64",
            target_os = "windows",
            target_env = "msvc"
        )) {
            assert_eq!(triple, "x86_64-pc-windows-msvc");
        } else if cfg!(all(
            target_arch = "aarch64",
            target_os = "windows",
            target_env = "msvc"
        )) {
            assert_eq!(triple, "aarch64-pc-windows-msvc");
        } else if cfg!(all(
            target_arch = "x86_64",
            target_os = "linux",
            target_env = "gnu"
        )) {
            assert_eq!(triple, "x86_64-unknown-linux-gnu");
        } else if cfg!(all(
            target_arch = "aarch64",
            target_os = "linux",
            target_env = "gnu"
        )) {
            assert_eq!(triple, "aarch64-unknown-linux-gnu");
        } else {
            panic!("unsupported host target triple in test");
        }
    }
}
