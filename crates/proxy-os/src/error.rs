use std::fmt;

use thiserror::Error;

use crate::route::RouteEntry;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteOperation {
    PhysicalDefault,
    Apply,
    Restore,
    Persist,
    Parse,
    Dns,
}

impl fmt::Display for RouteOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::PhysicalDefault => "physical_default",
            Self::Apply => "apply",
            Self::Restore => "restore",
            Self::Persist => "persist",
            Self::Parse => "parse",
            Self::Dns => "dns",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteErrorKind {
    AlreadyExists,
    NotFound,
    SpawnFailed,
    Failed,
    Persist,
    Parse,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandFailureKind {
    Spawn,
    Exited(i32),
    Timeout,
}

#[derive(Debug, Error, Clone)]
pub enum OsProxyError {
    #[error("unsupported platform")]
    UnsupportedPlatform,

    #[error("proxy operation failed: {0}")]
    OperationFailed(String),

    #[error("failed to read proxy state: {0}")]
    ReadFailed(String),

    #[error("failed to restore proxy snapshot: {0}")]
    RestoreFailed(String),

    /// The OS proxy WAS restored; only clearing the saved snapshot failed.
    #[error("proxy restored but snapshot could not be forgotten: {0}")]
    SnapshotForgetFailed(String),

    #[error("command {program} failed ({kind:?}): {detail}")]
    Command {
        program: String,
        kind: CommandFailureKind,
        detail: String,
        stderr: String,
        stdout: String,
    },

    #[error("route {operation} failed ({kind:?}): {detail}")]
    Route {
        operation: RouteOperation,
        kind: RouteErrorKind,
        detail: String,
    },

    /// Another owner already holds a route for this destination with a different
    /// gateway/interface. Apply was rolled back.
    #[error("route conflict for {destination}: existing route {existing}")]
    RouteConflict {
        destination: String,
        existing: String,
    },

    #[error("invalid input: {0}")]
    InvalidInput(String),

    /// An apply/restore failed AND some of our mutations could not be undone.
    /// `leftover` is exactly the set that is still live (and is persisted back
    /// into the snapshot so a later restore retries only those).
    #[error("{cause} (leftover routes: {}, dns pending: {dns_pending})", leftover.len())]
    RouteLeftover {
        cause: String,
        leftover: Vec<RouteEntry>,
        dns_pending: bool,
    },
}

impl OsProxyError {
    pub fn route(operation: RouteOperation, detail: impl Into<String>) -> Self {
        Self::route_kind(operation, RouteErrorKind::Failed, detail)
    }

    pub fn route_kind(
        operation: RouteOperation,
        kind: RouteErrorKind,
        detail: impl Into<String>,
    ) -> Self {
        Self::Route {
            operation,
            kind,
            detail: detail.into(),
        }
    }

    pub fn command(
        program: impl Into<String>,
        kind: CommandFailureKind,
        detail: impl Into<String>,
        stderr: impl Into<String>,
    ) -> Self {
        Self::Command {
            program: program.into(),
            kind,
            detail: detail.into(),
            stderr: stderr.into(),
            stdout: String::new(),
        }
    }

    /// Attaches captured stdout (some tools, e.g. netsh, print errors there).
    pub fn with_stdout(mut self, captured: impl Into<String>) -> Self {
        if let Self::Command { stdout, .. } = &mut self {
            *stdout = captured.into();
        }
        self
    }

    pub fn leftover(&self) -> Option<&[RouteEntry]> {
        match self {
            Self::RouteLeftover { leftover, .. } => Some(leftover.as_slice()),
            _ => None,
        }
    }

    pub fn command_ran(&self) -> bool {
        matches!(
            self,
            Self::Command {
                kind: CommandFailureKind::Exited(_),
                ..
            }
        )
    }

    pub fn route_error_kind(&self) -> Option<RouteErrorKind> {
        match self {
            Self::Route { kind, .. } => Some(*kind),
            Self::Command {
                kind: CommandFailureKind::Spawn,
                ..
            } => Some(RouteErrorKind::SpawnFailed),
            _ => None,
        }
    }

    pub fn command_stderr(&self) -> Option<&str> {
        match self {
            Self::Command { stderr, .. } => Some(stderr.as_str()),
            _ => None,
        }
    }
}
