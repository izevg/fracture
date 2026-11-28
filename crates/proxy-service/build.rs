//! Embeds the short git SHA (`FRACTURE_GIT_SHA`) for `--version` and `ServiceStatus.build`.

#[path = "../../build/cargo/git_sha.rs"]
mod git_sha;

fn main() {
    git_sha::emit_git_sha();
}
