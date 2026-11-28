//! Route error classifiers for the netsh/ip adapters (Windows and Linux only).

use crate::error::{CommandFailureKind, OsProxyError, RouteErrorKind};
use crate::route::{RouteApplyResult, RouteDeleteResult};

/// Failure text a classifier may inspect: some tools (netsh) report errors on stdout.
fn command_output_text(error: &OsProxyError) -> String {
    match error {
        OsProxyError::Command { stderr, stdout, .. } => format!("{stderr}\n{stdout}"),
        _ => String::new(),
    }
}

pub(crate) fn stderr_already_exists(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    text.contains("file exists")
        || text.contains("already exists")
        || text.contains("object already exists")
        || text.contains("eexist")
}

pub(crate) fn stderr_not_found(stderr: &str) -> bool {
    let text = stderr.to_ascii_lowercase();
    text.contains("not in table")
        || text.contains("no such process")
        || text.contains("esrch")
        || text.contains("not found")
        || text.contains("cannot find")
        || text.contains("no such file")
        || text.contains("no such device")
        || text.contains("enoent")
}

pub(crate) fn add_outcome_from_error(
    error: &OsProxyError,
) -> Result<RouteApplyResult, OsProxyError> {
    match error {
        OsProxyError::Command {
            kind: CommandFailureKind::Spawn,
            ..
        } => Err(error.clone()),
        OsProxyError::Command {
            kind: CommandFailureKind::Exited(_),
            ..
        } if stderr_already_exists(&command_output_text(error)) => {
            Ok(RouteApplyResult::Preexisting)
        }
        OsProxyError::Route {
            kind: RouteErrorKind::AlreadyExists,
            ..
        } => Ok(RouteApplyResult::Preexisting),
        _ => Err(error.clone()),
    }
}

pub(crate) fn delete_outcome_from_error(
    error: &OsProxyError,
) -> Result<RouteDeleteResult, OsProxyError> {
    match error {
        OsProxyError::Command {
            kind: CommandFailureKind::Spawn,
            ..
        } => Err(error.clone()),
        OsProxyError::Command {
            kind: CommandFailureKind::Exited(_),
            ..
        } if stderr_not_found(&command_output_text(error)) => Ok(RouteDeleteResult::AlreadyGone),
        OsProxyError::Route {
            kind: RouteErrorKind::NotFound,
            ..
        } => Ok(RouteDeleteResult::AlreadyGone),
        _ => Err(error.clone()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifier_reads_stdout_for_netsh_style_errors() {
        let error = OsProxyError::command(
            "netsh",
            CommandFailureKind::Exited(1),
            "exited",
            String::new(),
        )
        .with_stdout("Element not found.");
        assert_eq!(
            delete_outcome_from_error(&error).unwrap(),
            RouteDeleteResult::AlreadyGone
        );
        let hard = OsProxyError::command(
            "netsh",
            CommandFailureKind::Exited(1),
            "exited",
            "access denied",
        );
        assert!(delete_outcome_from_error(&hard).is_err());
    }

    #[test]
    fn spawn_failure_is_never_preexisting() {
        let error = OsProxyError::command(
            "ip",
            CommandFailureKind::Spawn,
            "failed to spawn ip: No such file",
            String::new(),
        );
        assert!(!error.command_ran());
        assert!(add_outcome_from_error(&error).is_err());
        assert!(delete_outcome_from_error(&error).is_err());
    }

    #[test]
    fn exited_file_exists_is_preexisting() {
        let error = OsProxyError::command(
            "/usr/sbin/ip",
            CommandFailureKind::Exited(2),
            "exited",
            "RTNETLINK answers: File exists",
        );
        assert_eq!(
            add_outcome_from_error(&error).unwrap(),
            RouteApplyResult::Preexisting
        );
    }
}
