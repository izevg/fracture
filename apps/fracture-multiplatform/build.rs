#[path = "../../build/cargo/git_sha.rs"]
mod git_sha;
#[path = "tauri/stamp/mod.rs"]
mod stamp;

fn main() {
    git_sha::emit_git_sha();
    println!("cargo:rerun-if-env-changed=FRACTURE_UPDATER_PUBLIC_KEY");
    release_stamp_gate();
    if let Err(error) = tauri_build::try_build(
        tauri_build::Attributes::new()
            .plugin(
                "android-vpn",
                tauri_build::InlinedPlugin::new()
                    .commands(proxy_core_acl_commands())
                    .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
            )
            .plugin(
                "android-settings",
                tauri_build::InlinedPlugin::new()
                    .commands(proxy_core_acl_commands())
                    .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
            )
            .plugin(
                "android-vk-auth",
                tauri_build::InlinedPlugin::new()
                    .commands(proxy_core_acl_commands())
                    .default_permission(tauri_build::DefaultPermissionRule::AllowAllCommands),
            ),
    ) {
        panic!("tauri_build failed: {error:#}");
    }
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("android") => {
            println!("cargo:rustc-link-arg-cdylib=-Wl,-z,max-page-size=16384");
            println!("cargo:rustc-link-arg-cdylib=-Wl,-z,common-page-size=16384");
        }
        Ok("macos") => macos_sma::compile(),
        _ => {}
    }
}

/// SA-02 `ANDROID_INLINE_PLUGIN_COMMANDS` — kept local so `build.rs` has no crate dep.
const fn proxy_core_acl_commands() -> &'static [&'static str] {
    &["registerListener", "removeListener"]
}

#[cfg(target_os = "macos")]
mod macos_sma {
    use std::env;
    use std::path::PathBuf;
    use std::process::Command;

    pub fn compile() {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
        let lib_path = out_dir.join("libfracture_sma.a");
        let swift_src = PathBuf::from("bundle/macos/FractureServiceManagement.swift");

        println!("cargo:rerun-if-changed=bundle/macos/FractureServiceManagement.swift");
        println!("cargo:rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
        let swift_target = swift_target_triple();

        let status = Command::new("swiftc")
            .args([
                "-target",
                swift_target.as_str(),
                // Back-deployment below macOS 12 would auto-link swiftCompatibility*
                // shims that are absent from the cargo link line; the shim uses no
                // back-deployed Swift features (SMAppService is guarded by #available).
                "-runtime-compatibility-version",
                "none",
                "-Xfrontend",
                "-disable-autolinking-runtime-compatibility-concurrency",
                "-emit-library",
                "-static",
                "-o",
                lib_path.to_str().expect("lib path"),
                swift_src.to_str().expect("swift src"),
                "-framework",
                "ServiceManagement",
                "-framework",
                "Foundation",
            ])
            .status()
            .unwrap_or_else(|error| panic!("swiftc spawn (-target {swift_target}): {error}"));

        if !status.success() {
            panic!(
                "swiftc failed to compile FractureServiceManagement.swift (-target {swift_target})"
            );
        }

        println!("cargo:rustc-link-lib=framework=ServiceManagement");
        println!("cargo:rustc-link-lib=framework=Foundation");
        println!(
            "cargo:rustc-link-arg=-Wl,-force_load,{}",
            lib_path.display()
        );
    }

    fn swift_target_triple() -> String {
        let cargo_arch = env::var("CARGO_CFG_TARGET_ARCH").expect("CARGO_CFG_TARGET_ARCH");
        let (swift_arch, default_min) = match cargo_arch.as_str() {
            "aarch64" => ("arm64", "11.0"),
            "x86_64" => ("x86_64", "10.13"),
            other => panic!("unsupported macOS target arch for swiftc shim: {other}"),
        };
        let min_os = env::var("MACOSX_DEPLOYMENT_TARGET")
            .ok()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| default_min.to_owned());
        format!("{swift_arch}-apple-macos{min_os}")
    }
}

#[cfg(not(target_os = "macos"))]
mod macos_sma {
    pub fn compile() {}
}

/// D6: a desktop release build must not bundle a stale `bundle-staging` (RC-R).
fn release_stamp_gate() {
    use std::process::Command;

    println!("cargo:rerun-if-changed=bundle-staging/STAMP");
    println!("cargo:rerun-if-env-changed=FRACTURE_SKIP_STAGE_STAMP");
    // Rerun on every commit (also in linked worktrees, where `.git` is a file), so a
    // cached pass cannot ship a stale sidecar after a new commit without restaging.
    for path in ["HEAD", "logs/HEAD"] {
        if let Some(out) = Command::new("git")
            .args(["rev-parse", "--git-path", path])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
        {
            println!("cargo:rerun-if-changed={}", out.trim());
        }
    }

    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if std::env::var("PROFILE").as_deref() != Ok("release")
        || target_os == "android"
        || target_os == "ios"
    {
        return;
    }
    if std::env::var_os("FRACTURE_SKIP_STAGE_STAMP").is_some_and(|v| v == "1") {
        println!("cargo:warning=FRACTURE_SKIP_STAGE_STAMP=1: bundle-staging freshness NOT verified (dev only)");
        return;
    }

    let version = std::env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION");
    let head = Command::new("git")
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .and_then(|out| String::from_utf8(out.stdout).ok())
        .unwrap_or_default();
    if head.trim().is_empty() {
        panic!(
            "release build: `git rev-parse HEAD` failed, cannot verify bundle-staging/STAMP \
             (set FRACTURE_SKIP_STAGE_STAMP=1 for dev builds only)"
        );
    }
    let stamp_text = std::fs::read_to_string("bundle-staging/STAMP").ok();
    if let Err(error) = stamp::check_stamp(stamp_text.as_deref(), &version, &head) {
        panic!(
            "release build refused: {error}. Run scripts/release/stage/<os>.sh at the repo root \
             (builds fracture-service + xray and writes the STAMP) before `cargo tauri build`."
        );
    }
}
