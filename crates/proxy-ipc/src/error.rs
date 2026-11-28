//! IPC transport errors.

use std::io;

use thiserror::Error;

/// Errors raised by the IPC transport layer.
#[derive(Debug, Error)]
pub enum IpcError {
    #[error("frame exceeds maximum size of {max} bytes (declared {declared})")]
    FrameTooLarge { declared: u32, max: usize },

    #[error("invalid frame: {0}")]
    InvalidFrame(String),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("connection closed")]
    ConnectionClosed,

    #[error("IPC read timed out")]
    Timeout,

    #[error("unsupported on this platform: {0}")]
    Unsupported(String),
}

impl IpcError {
    /// Returns `true` when the error indicates a clean end-of-stream.
    pub fn is_connection_closed(&self) -> bool {
        matches!(self, Self::ConnectionClosed)
            || matches!(self, Self::Io(err) if err.kind() == io::ErrorKind::UnexpectedEof)
    }
}
