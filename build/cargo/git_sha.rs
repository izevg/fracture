//! Shared by crate `build.rs` files via `#[path]`: emits `FRACTURE_GIT_SHA` (short HEAD sha).

use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let out = Command::new("git").args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8(out.stdout).ok())
        .flatten()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

pub fn emit_git_sha() {
    // `logs/HEAD` changes on every commit (also in linked worktrees, where `.git` is a file).
    for path in ["HEAD", "logs/HEAD"] {
        if let Some(p) = git(&["rev-parse", "--git-path", path]) {
            println!("cargo:rerun-if-changed={p}");
        }
    }
    let sha = git(&["rev-parse", "HEAD"])
        .map(|full| full.chars().take(7).collect::<String>())
        .unwrap_or_else(|| "unknown".to_owned());
    println!("cargo:rustc-env=FRACTURE_GIT_SHA={sha}");
}
