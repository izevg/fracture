use std::path::Path;
use std::process::Command;

use crate::error::{CommandFailureKind, OsProxyError};

const UNIX_BIN_ALLOWLIST: &[&str] = &["/usr/sbin", "/sbin", "/usr/bin", "/bin"];

pub fn run_os_process(program: &str, args: &[&str]) -> Result<String, OsProxyError> {
    let output = Command::new(program).args(args).output().map_err(|error| {
        OsProxyError::command(
            program,
            CommandFailureKind::Spawn,
            format!("failed to spawn {program}: {error}"),
            String::new(),
        )
    })?;

    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();

    if !output.status.success() {
        let code = output.status.code().unwrap_or(-1);
        return Err(OsProxyError::command(
            program,
            CommandFailureKind::Exited(code),
            format!(
                "{program} {} exited with {code}: {}",
                args.join(" "),
                stderr.trim()
            ),
            stderr,
        )
        .with_stdout(stdout));
    }

    Ok(stdout)
}

pub fn resolve_allowed_binary(name: &str) -> Result<String, OsProxyError> {
    let path = Path::new(name);
    if path.is_absolute() {
        return Ok(name.to_string());
    }

    for dir in UNIX_BIN_ALLOWLIST {
        let candidate = Path::new(dir).join(name);
        if candidate.is_file() {
            return Ok(candidate.to_string_lossy().into_owned());
        }
    }

    Err(OsProxyError::command(
        name,
        CommandFailureKind::Spawn,
        format!("{name} not found in allowlist /usr/sbin:/sbin:/usr/bin:/bin"),
        String::new(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn resolve_keeps_absolute_path() {
        assert_eq!(
            resolve_allowed_binary("/usr/sbin/ip").unwrap(),
            "/usr/sbin/ip"
        );
    }

    #[test]
    fn resolve_missing_relative_is_spawn() {
        let error = resolve_allowed_binary("fracture-no-such-bin").unwrap_err();
        assert_eq!(
            error.route_error_kind(),
            Some(crate::error::RouteErrorKind::SpawnFailed)
        );
        assert!(!error.command_ran());
    }
}
