//! IPC helpers and user-friendly error mapping for the tray app.

use std::time::Duration;

use proxy_core::consts::service::{CONNECT_IPC_TIMEOUT_MS, RELAY_CONNECT_BUDGET_MS};
use proxy_core::{IpcCommand, IpcErrorKind, IpcResponse, ProxyError};
use proxy_ipc::{IpcClient, IpcError};
use thiserror::Error;

/// Tray-side error type mapped to strings safe for UI display.
#[derive(Debug, Error)]
pub enum TrayError {
    #[error("{0}")]
    Service(ProxyError),

    #[error("{0}")]
    Ipc(ProxyError),

    #[error("{0}")]
    Unexpected(ProxyError),
}

impl From<TrayError> for String {
    fn from(error: TrayError) -> String {
        error.into_message()
    }
}

impl TrayError {
    pub fn into_message(self) -> String {
        self.to_string()
    }

    pub fn kind(&self) -> IpcErrorKind {
        match self {
            Self::Service(error) | Self::Ipc(error) | Self::Unexpected(error) => error.kind,
        }
    }

    /// True only when the background service could not be reached or timed out,
    /// never for explicit service rejections, permission denials, or malformed responses.
    pub fn is_service_unavailable(&self) -> bool {
        matches!(
            self,
            Self::Ipc(error) if matches!(error.kind, IpcErrorKind::Io | IpcErrorKind::ServiceBusy)
        )
    }

    pub fn unexpected(kind: IpcErrorKind, message: impl Into<String>) -> Self {
        Self::Unexpected(ProxyError::with_kind(kind, kind.as_code(), message))
    }
}

impl From<IpcError> for TrayError {
    fn from(error: IpcError) -> Self {
        Self::Ipc(map_ipc_error(&error))
    }
}

/// Prefer the canonical outer `{kind,message}` frame; fall back to nested legacy `error`.
fn error_from_frame(kind: IpcErrorKind, message: &str, error: &ProxyError) -> ProxyError {
    let mut out = error.clone();
    if !message.is_empty() {
        out.kind = kind;
        out.user_message = message.to_string();
        if out.code.is_empty() {
            out.code = kind.as_code().to_string();
        }
        return out;
    }
    if out.user_message.is_empty() && out.code.is_empty() {
        return ProxyError::new(kind, kind.as_code(), kind.as_code());
    }
    if out.kind == IpcErrorKind::Internal && kind != IpcErrorKind::Internal {
        out.kind = kind;
    }
    out
}

fn map_ipc_error(error: &IpcError) -> ProxyError {
    match error {
        IpcError::Io(io) => match io.kind() {
            std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound => {
                ProxyError::with_kind(
                    IpcErrorKind::Io,
                    IpcErrorKind::Io.as_code(),
                    "Fracture service is not running. Start the service and try again.",
                )
            }
            std::io::ErrorKind::PermissionDenied => ProxyError::with_kind(
                IpcErrorKind::Unauthorized,
                IpcErrorKind::Unauthorized.as_code(),
                "Permission denied while connecting to Fracture service.",
            ),
            _ => ProxyError::with_kind(
                IpcErrorKind::Io,
                IpcErrorKind::Io.as_code(),
                format!("Could not reach Fracture service: {io}"),
            ),
        },
        IpcError::ConnectionClosed => ProxyError::with_kind(
            IpcErrorKind::Io,
            IpcErrorKind::Io.as_code(),
            "Connection to Fracture service closed unexpectedly.",
        ),
        IpcError::Timeout => ProxyError::with_kind(
            IpcErrorKind::ServiceBusy,
            IpcErrorKind::ServiceBusy.as_code(),
            "Timed out waiting for Fracture service response.",
        ),
        IpcError::Serde(err) => ProxyError::with_kind(
            IpcErrorKind::InvalidInput,
            IpcErrorKind::InvalidInput.as_code(),
            format!("Invalid response from Fracture service: {err}"),
        ),
        IpcError::FrameTooLarge { .. } | IpcError::InvalidFrame(_) => ProxyError::with_kind(
            IpcErrorKind::InvalidInput,
            IpcErrorKind::InvalidInput.as_code(),
            "Received an invalid response from Fracture service.",
        ),
        IpcError::Unsupported(message) => ProxyError::with_kind(
            IpcErrorKind::Unsupported,
            IpcErrorKind::Unsupported.as_code(),
            format!("Unsupported on this platform: {message}"),
        ),
    }
}

/// Connects to the service and runs a single IPC command.
pub async fn ipc_call(command: IpcCommand) -> Result<Vec<IpcResponse>, TrayError> {
    let mut client = IpcClient::connect().await?;
    match connect_read_timeout(&command) {
        Some(timeout) => client.call_with_timeout(command, timeout).await,
        None => client.call(command).await,
    }
    .map_err(TrayError::from)
}

/// Commands that run probes, relays, or engine restarts answer only after
/// multi-step network/process budgets; they get an extended read timeout
/// (canon.connect-carousel-amend1 R5). Everything else keeps the 15s default.
fn connect_read_timeout(command: &IpcCommand) -> Option<Duration> {
    let direct = u64::from(CONNECT_IPC_TIMEOUT_MS);
    let wait_ms = match command {
        IpcCommand::Connect {
            allow_relay_fallback: Some(true),
            ..
        }
        | IpcCommand::Connect {
            preferred_binding_id: Some(_),
            ..
        }
        | IpcCommand::CompareTransportPaths {
            allow_relay_fallback: Some(true),
        } => direct + RELAY_CONNECT_BUDGET_MS,
        IpcCommand::EnableProxy
        | IpcCommand::Connect { .. }
        | IpcCommand::CompareTransportPaths { .. }
        | IpcCommand::TestVkTurnCredentials
        | IpcCommand::RestartEngine
        | IpcCommand::SaveConfig { .. }
        | IpcCommand::SelectProfile { .. } => direct,
        _ => return None,
    };
    Some(Duration::from_millis(wait_ms))
}

/// Maps the first terminal IPC response to `Ok(())` or a service error.
pub fn expect_ok(responses: &[IpcResponse]) -> Result<(), TrayError> {
    match responses.last() {
        Some(IpcResponse::Ok) => Ok(()),
        Some(IpcResponse::Error {
            kind,
            message,
            error,
        }) => Err(TrayError::Service(error_from_frame(*kind, message, error))),
        Some(other) => Err(TrayError::unexpected(
            IpcErrorKind::InvalidInput,
            format!("expected ok response, got {other:?}"),
        )),
        None => Err(TrayError::unexpected(
            IpcErrorKind::InvalidInput,
            "empty IPC response",
        )),
    }
}

/// Extracts a typed payload from IPC responses.
pub fn extract_response<T>(
    responses: &[IpcResponse],
    extract: impl Fn(&IpcResponse) -> Option<T>,
) -> Result<T, TrayError> {
    for response in responses {
        if let Some(value) = extract(response) {
            return Ok(value);
        }
        if let IpcResponse::Error {
            kind,
            message,
            error,
        } = response
        {
            return Err(TrayError::Service(error_from_frame(*kind, message, error)));
        }
    }

    Err(TrayError::unexpected(
        IpcErrorKind::InvalidInput,
        "expected IPC payload was missing",
    ))
}

/// Runs a subscription command, invoking `on_progress` for each progress frame.
pub async fn ipc_subscription_call<F>(
    command: IpcCommand,
    mut on_progress: F,
) -> Result<
    (
        proxy_core::SubscriptionMetadata,
        Vec<proxy_core::SubscriptionProgress>,
    ),
    TrayError,
>
where
    F: FnMut(proxy_core::SubscriptionProgress),
{
    let mut client = IpcClient::connect().await?;
    client.send_command(command).await?;

    let mut phases = Vec::new();
    let frame_timeout = Duration::from_millis(u64::from(CONNECT_IPC_TIMEOUT_MS));

    loop {
        let response = client.receive_response_with_timeout(frame_timeout).await?;
        match response {
            IpcResponse::Progress { progress } => {
                on_progress(progress.clone());
                phases.push(progress);
            }
            IpcResponse::Subscription { metadata } => {
                return Ok((metadata, phases));
            }
            IpcResponse::Error {
                kind,
                message,
                error,
            } => return Err(TrayError::Service(error_from_frame(kind, &message, &error))),
            other => {
                return Err(TrayError::unexpected(
                    IpcErrorKind::InvalidInput,
                    format!("unexpected subscription response: {other:?}"),
                ));
            }
        }
    }
}

#[cfg(test)]
mod connect_timeout_tests {
    use super::*;

    #[test]
    fn only_engine_starting_commands_get_the_connect_timeout() {
        let long = Some(std::time::Duration::from_millis(45_000));
        assert_eq!(connect_read_timeout(&IpcCommand::EnableProxy), long);
        assert_eq!(
            connect_read_timeout(&IpcCommand::Connect {
                mode: None,
                allow_relay_fallback: None,
                preferred_binding_id: None,
            }),
            long
        );
        assert_eq!(connect_read_timeout(&IpcCommand::RestartEngine), long);
        assert_eq!(connect_read_timeout(&IpcCommand::GetStatus), None);
        assert_eq!(connect_read_timeout(&IpcCommand::DisableProxy), None);
    }

    #[test]
    fn opted_in_connect_keeps_the_ipc_open_for_the_full_relay_budget() {
        let opted_in = IpcCommand::Connect {
            mode: None,
            allow_relay_fallback: Some(true),
            preferred_binding_id: None,
        };
        let opted_out = IpcCommand::Connect {
            mode: None,
            allow_relay_fallback: Some(false),
            preferred_binding_id: None,
        };

        let relay_timeout = connect_read_timeout(&opted_in);
        let direct_timeout = connect_read_timeout(&opted_out);

        assert_eq!(relay_timeout, Some(std::time::Duration::from_secs(120)));
        assert_eq!(direct_timeout, Some(std::time::Duration::from_secs(45)));
    }

    #[test]
    fn compare_transport_paths_gets_relay_budget_when_relays_enabled() {
        let with_relays = IpcCommand::CompareTransportPaths {
            allow_relay_fallback: Some(true),
        };
        let direct_only = IpcCommand::CompareTransportPaths {
            allow_relay_fallback: Some(false),
        };
        assert_eq!(
            connect_read_timeout(&with_relays),
            Some(std::time::Duration::from_secs(120))
        );
        assert_eq!(
            connect_read_timeout(&direct_only),
            Some(std::time::Duration::from_secs(45))
        );
        assert_eq!(
            connect_read_timeout(&IpcCommand::TestVkTurnCredentials),
            Some(std::time::Duration::from_secs(45))
        );
    }
}
