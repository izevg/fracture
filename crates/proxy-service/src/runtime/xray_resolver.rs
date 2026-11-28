//! Resolves the Xray executable for production bundles, build artifacts, and dev fallbacks.

use std::path::{Path, PathBuf};

use proxy_core::xray::artifact::{artifact_path_for_triple, host_target_triple, xray_binary_name};
use proxy_ipc::paths::env::{read_env, FRACTURE_XRAY, LEGACY_XRAY};

/// How the resolved Xray path was chosen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrayBinSource {
    EnvOverride,
    ExecutableRelative,
    BuildArtifact,
    PlatformInstall,
    DevHomebrew,
    DevPath,
    FallbackUnresolved,
}

/// Result of scanning candidate locations for the Xray binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XrayBinResolution {
    pub path: PathBuf,
    pub source: XrayBinSource,
    pub searched: Vec<PathBuf>,
    pub found: bool,
}

/// Resolves Xray using `std::env::current_exe()` as the anchor for relative paths.
pub fn resolve() -> XrayBinResolution {
    let exe = std::env::current_exe().ok();
    resolve_with_exe(exe.as_deref())
}

/// Resolves Xray with an optional executable path (for tests and explicit anchors).
pub fn resolve_with_exe(exe: Option<&Path>) -> XrayBinResolution {
    let mut searched = Vec::new();

    if let Some(env_path) = env_override_path() {
        searched.push(env_path.clone());
        if env_path.is_file() {
            return XrayBinResolution {
                path: env_path,
                source: XrayBinSource::EnvOverride,
                searched,
                found: true,
            };
        }
    }

    if let Some(exe_path) = exe {
        for candidate in executable_relative_candidates(exe_path) {
            searched.push(candidate.clone());
            if candidate.is_file() {
                return XrayBinResolution {
                    path: candidate,
                    source: XrayBinSource::ExecutableRelative,
                    searched,
                    found: true,
                };
            }
        }

        if let Some(repo_root) = find_product_root_from(exe_path) {
            let artifact = artifact_path_for_triple(&repo_root, host_target_triple());
            searched.push(artifact.clone());
            if artifact.is_file() {
                return XrayBinResolution {
                    path: artifact,
                    source: XrayBinSource::BuildArtifact,
                    searched,
                    found: true,
                };
            }
        }
    }

    for candidate in platform_install_candidates() {
        searched.push(candidate.clone());
        if candidate.is_file() {
            return XrayBinResolution {
                path: candidate,
                source: XrayBinSource::PlatformInstall,
                searched,
                found: true,
            };
        }
    }

    for candidate in dev_fallback_candidates() {
        searched.push(candidate.clone());
        if candidate.is_file() {
            let source = if candidate.to_string_lossy().contains("homebrew")
                || candidate.starts_with("/opt/homebrew")
                || candidate.starts_with("/usr/local/opt")
            {
                XrayBinSource::DevHomebrew
            } else {
                XrayBinSource::DevPath
            };
            return XrayBinResolution {
                path: candidate,
                source,
                searched,
                found: true,
            };
        }
    }

    let fallback = PathBuf::from(xray_binary_name());
    searched.push(fallback.clone());

    XrayBinResolution {
        path: fallback,
        source: XrayBinSource::FallbackUnresolved,
        searched,
        found: false,
    }
}

/// User-facing message when no usable Xray binary was found.
pub fn format_not_found_message(resolution: &XrayBinResolution) -> String {
    let searched = format_searched_paths(&resolution.searched);
    format!(
        "Xray binary not found. Set FRACTURE_XRAY to an absolute path, build with ./build/xray/build.sh, \
         or install Xray for development. Searched: {searched}"
    )
}

pub fn format_searched_paths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|path| path.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

/// Stable snake_case label for diagnostics and IPC status payloads.
pub fn source_label(source: XrayBinSource) -> &'static str {
    match source {
        XrayBinSource::EnvOverride => "env_override",
        XrayBinSource::ExecutableRelative => "executable_relative",
        XrayBinSource::BuildArtifact => "build_artifact",
        XrayBinSource::PlatformInstall => "platform_install",
        XrayBinSource::DevHomebrew => "dev_homebrew",
        XrayBinSource::DevPath => "dev_path",
        XrayBinSource::FallbackUnresolved => "fallback_unresolved",
    }
}

fn env_override_path() -> Option<PathBuf> {
    read_env(FRACTURE_XRAY, LEGACY_XRAY).and_then(|path| {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(PathBuf::from(trimmed))
        }
    })
}

fn executable_relative_candidates(exe: &Path) -> Vec<PathBuf> {
    let exe_dir = exe.parent().unwrap_or_else(|| Path::new("."));
    let name = xray_binary_name();
    let mut candidates = vec![exe_dir.join(name), exe_dir.join("bin").join(name)];
    candidates.extend(macos_bundle_candidates(exe_dir));
    candidates
}

#[cfg(target_os = "macos")]
fn macos_bundle_candidates(exe_dir: &Path) -> Vec<PathBuf> {
    let mut candidates = vec![exe_dir.join("../Resources/xray")];
    if let Ok(mac_os) = exe_dir.join("..").canonicalize() {
        candidates.push(mac_os.join("Resources").join("xray"));
    }
    candidates
}

#[cfg(not(target_os = "macos"))]
fn macos_bundle_candidates(_exe_dir: &Path) -> Vec<PathBuf> {
    Vec::new()
}

fn platform_install_candidates() -> Vec<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return vec![proxy_ipc::paths::product::default_program_files_bin_dir().join("xray.exe")];
    }
    #[cfg(not(target_os = "windows"))]
    {
        Vec::new()
    }
}

fn dev_fallback_candidates() -> Vec<PathBuf> {
    if !dev_xray_fallback_enabled() {
        return Vec::new();
    }

    let mut candidates = vec![
        PathBuf::from("/opt/homebrew/opt/xray/bin/xray"),
        PathBuf::from("/usr/local/bin/xray"),
    ];

    if let Ok(output) = std::process::Command::new("which").arg("xray").output() {
        if output.status.success() {
            let resolved = String::from_utf8_lossy(&output.stdout).trim().to_string();
            if !resolved.is_empty() {
                candidates.push(PathBuf::from(resolved));
            }
        }
    }

    candidates
}

/// Dev-only Xray discovery (Homebrew, PATH). Disabled in release builds unless explicitly allowed.
fn dev_xray_fallback_enabled() -> bool {
    if cfg!(debug_assertions) {
        return true;
    }
    matches!(
        std::env::var("FRACTURE_ALLOW_DEV_XRAY_FALLBACK"),
        Ok(value) if value == "1" || value.eq_ignore_ascii_case("true")
    )
}

/// Walks parents from `start` looking for `build/xray/pins/xray.txt` (repo / product root).
fn find_product_root_from(start: &Path) -> Option<PathBuf> {
    let mut cursor = start.parent();
    for _ in 0..8 {
        if let Some(dir) = cursor {
            if dir.join("build/xray/pins/xray.txt").is_file() {
                return Some(dir.to_path_buf());
            }
            cursor = dir.parent();
        } else {
            break;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::Mutex;

    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn with_env_lock<F: FnOnce()>(f: F) {
        let _guard = ENV_LOCK.lock().expect("env lock poisoned");
        f();
    }

    fn write_executable(path: &Path, body: &str) {
        fs::write(path, body).expect("write");
        #[cfg(unix)]
        {
            let mut perms = fs::metadata(path).expect("metadata").permissions();
            perms.set_mode(0o755);
            fs::set_permissions(path, perms).expect("chmod");
        }
    }

    #[test]
    #[cfg(unix)]
    fn env_override_wins_over_local_candidate() {
        with_env_lock(|| {
            std::env::remove_var("FRACTURE_XRAY");
            std::env::remove_var("ACCESS_PROXY_XRAY");

            let dir = tempfile::tempdir().expect("tempdir");
            let env_bin = dir.path().join("env-xray.sh");
            write_executable(
                &env_bin,
                "#!/bin/sh\nif [ \"$1\" = \"version\" ]; then echo mock; fi\n",
            );

            std::env::set_var("FRACTURE_XRAY", env_bin.to_string_lossy().as_ref());

            let exe = dir.path().join("fracture-service");
            write_executable(&exe, "#!/bin/sh\nexit 0\n");

            let resolution = resolve_with_exe(Some(&exe));
            assert!(resolution.found);
            assert_eq!(resolution.source, XrayBinSource::EnvOverride);
            assert_eq!(resolution.path, env_bin);

            std::env::remove_var("FRACTURE_XRAY");
            std::env::remove_var("ACCESS_PROXY_XRAY");
        });
    }

    #[test]
    #[cfg(unix)]
    fn executable_relative_candidate_precedes_dev_homebrew() {
        with_env_lock(|| {
            std::env::remove_var("FRACTURE_XRAY");
            std::env::remove_var("ACCESS_PROXY_XRAY");

            let dir = tempfile::tempdir().expect("tempdir");
            let exe = dir.path().join("fracture-service");
            write_executable(&exe, "#!/bin/sh\nexit 0\n");

            let beside = dir.path().join("xray");
            write_executable(&beside, "#!/bin/sh\nexit 0\n");

            let resolution = resolve_with_exe(Some(&exe));
            assert!(resolution.found);
            assert_eq!(resolution.source, XrayBinSource::ExecutableRelative);
            assert_eq!(resolution.path, beside);
        });
    }

    #[test]
    #[cfg(unix)]
    fn build_artifact_candidate_when_repo_marker_present() {
        with_env_lock(|| {
            std::env::remove_var("FRACTURE_XRAY");
            std::env::remove_var("ACCESS_PROXY_XRAY");

            let dir = tempfile::tempdir().expect("tempdir");
            fs::create_dir_all(dir.path().join("build/xray/pins")).expect("mkdir");
            fs::write(dir.path().join("build/xray/pins/xray.txt"), "v25.10.15").expect("write pin");

            let triple = host_target_triple();
            let artifact_dir = dir.path().join("target/xray").join(triple);
            fs::create_dir_all(&artifact_dir).expect("mkdir artifact");
            let artifact = artifact_dir.join("xray");
            write_executable(&artifact, "#!/bin/sh\nexit 0\n");

            let exe = dir.path().join("target/debug/fracture-service");
            fs::create_dir_all(exe.parent().expect("parent")).expect("mkdir");
            write_executable(&exe, "#!/bin/sh\nexit 0\n");

            let resolution = resolve_with_exe(Some(&exe));
            assert!(resolution.found);
            assert_eq!(resolution.source, XrayBinSource::BuildArtifact);
            assert_eq!(resolution.path, artifact);
        });
    }

    #[test]
    fn not_found_message_includes_searched_paths_and_hints() {
        let resolution = XrayBinResolution {
            path: PathBuf::from("xray"),
            source: XrayBinSource::FallbackUnresolved,
            searched: vec![
                PathBuf::from("/tmp/fracture/xray"),
                PathBuf::from("/opt/homebrew/opt/xray/bin/xray"),
            ],
            found: false,
        };

        let message = format_not_found_message(&resolution);
        assert!(message.contains("FRACTURE_XRAY"));
        assert!(message.contains("build/xray/build.sh"));
        assert!(message.contains("/tmp/fracture/xray"));
    }

    #[test]
    #[cfg(unix)]
    fn isolated_exe_records_candidate_paths() {
        with_env_lock(|| {
            std::env::remove_var("FRACTURE_XRAY");
            std::env::remove_var("ACCESS_PROXY_XRAY");

            let dir = tempfile::tempdir().expect("tempdir");
            let exe = dir.path().join("missing-service");
            write_executable(&exe, "#!/bin/sh\nexit 0\n");

            let resolution = resolve_with_exe(Some(&exe));
            assert!(
                resolution
                    .searched
                    .iter()
                    .any(|path| path == &dir.path().join("xray")),
                "expected executable-relative candidate in {:?}",
                resolution.searched
            );
        });
    }
}
