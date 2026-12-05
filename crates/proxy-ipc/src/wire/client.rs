//! IPC client for tray → service communication.

use std::time::Duration;

use proxy_core::{IpcCommand, IpcResponse};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::error::IpcError;
use crate::paths;
use crate::transport::PlatformStream;
use crate::wire::protocol::{read_frame_with_timeout, write_frame, READ_FRAME_TIMEOUT};

/// Client handle for sending commands and receiving responses from the service.
pub struct IpcClient {
    stream: PlatformStream,
}

impl IpcClient {
    /// Connects to the service using [`ipc_endpoint`](crate::paths::ipc_endpoint).
    pub async fn connect() -> Result<Self, IpcError> {
        Self::connect_to(paths::ipc_endpoint()).await
    }

    /// Connects to an explicit IPC endpoint (e.g. legacy Access Proxy socket during migration).
    pub async fn connect_to(endpoint: impl AsRef<str>) -> Result<Self, IpcError> {
        let stream = PlatformStream::connect(endpoint.as_ref()).await?;
        Ok(Self { stream })
    }

    /// Sends a single command frame to the service.
    pub async fn send_command(&mut self, command: IpcCommand) -> Result<(), IpcError> {
        send_command_on(&mut self.stream, command).await
    }

    /// Receives the next response frame from the service.
    pub async fn receive_response(&mut self) -> Result<IpcResponse, IpcError> {
        receive_response_from(&mut self.stream, READ_FRAME_TIMEOUT).await
    }

    /// Receives the next response frame with an explicit per-frame read timeout.
    pub async fn receive_response_with_timeout(
        &mut self,
        read_timeout: Duration,
    ) -> Result<IpcResponse, IpcError> {
        receive_response_from(&mut self.stream, read_timeout).await
    }

    /// Sends a command and collects responses until a terminal (non-progress) frame.
    pub async fn call(&mut self, command: IpcCommand) -> Result<Vec<IpcResponse>, IpcError> {
        call_on(&mut self.stream, command, READ_FRAME_TIMEOUT).await
    }

    /// Like [`Self::call`] with a per-frame read timeout, for commands that may
    /// legitimately stay silent longer than [`READ_FRAME_TIMEOUT`] (Connect).
    pub async fn call_with_timeout(
        &mut self,
        command: IpcCommand,
        read_timeout: Duration,
    ) -> Result<Vec<IpcResponse>, IpcError> {
        call_on(&mut self.stream, command, read_timeout).await
    }
}

async fn send_command_on<S>(stream: &mut S, command: IpcCommand) -> Result<(), IpcError>
where
    S: AsyncWrite + Unpin,
{
    let payload = serde_json::to_vec(&command)?;
    write_frame(stream, &payload).await
}

async fn receive_response_from<S>(
    stream: &mut S,
    read_timeout: Duration,
) -> Result<IpcResponse, IpcError>
where
    S: AsyncRead + Unpin,
{
    let payload = read_frame_with_timeout(stream, read_timeout).await?;
    Ok(serde_json::from_slice(&payload)?)
}

async fn call_on<S>(
    stream: &mut S,
    command: IpcCommand,
    read_timeout: Duration,
) -> Result<Vec<IpcResponse>, IpcError>
where
    S: AsyncRead + AsyncWrite + Unpin,
{
    send_command_on(stream, command).await?;

    let mut responses = Vec::new();
    loop {
        let response = receive_response_from(stream, read_timeout).await?;
        let terminal = !is_progress(&response);
        responses.push(response);
        if terminal {
            break;
        }
    }

    Ok(responses)
}

fn is_progress(response: &IpcResponse) -> bool {
    matches!(response, IpcResponse::Progress { .. })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::protocol::read_frame;
    use proxy_core::profile::progress::{SubscriptionProgress, SubscriptionProgressPhase};
    use tokio::io::duplex;

    #[tokio::test]
    async fn call_collects_until_terminal_response() {
        let (mut client_io, server_io) = duplex(64 * 1024);
        let client_task = tokio::spawn(async move {
            call_on(&mut client_io, IpcCommand::GetStatus, READ_FRAME_TIMEOUT)
                .await
                .unwrap()
        });

        let mut server = server_io;
        let command_payload = read_frame(&mut server).await.unwrap();
        let command: IpcCommand = serde_json::from_slice(&command_payload).unwrap();
        assert_eq!(command, IpcCommand::GetStatus);

        write_frame(
            &mut server,
            &serde_json::to_vec(&IpcResponse::ok()).unwrap(),
        )
        .await
        .unwrap();

        let responses = client_task.await.unwrap();
        assert_eq!(responses, vec![IpcResponse::Ok]);
    }

    #[tokio::test]
    async fn call_skips_progress_until_terminal() {
        let (mut client_io, mut server_io) = duplex(64 * 1024);
        let client_task = tokio::spawn(async move {
            call_on(
                &mut client_io,
                IpcCommand::UpdateSubscription,
                READ_FRAME_TIMEOUT,
            )
            .await
            .unwrap()
        });

        read_frame(&mut server_io).await.unwrap();

        let progress = IpcResponse::Progress {
            progress: SubscriptionProgress {
                phase: SubscriptionProgressPhase::Downloading,
                message: Some("fetching".into()),
            },
        };
        write_frame(&mut server_io, &serde_json::to_vec(&progress).unwrap())
            .await
            .unwrap();

        write_frame(
            &mut server_io,
            &serde_json::to_vec(&IpcResponse::Ok).unwrap(),
        )
        .await
        .unwrap();

        let responses = client_task.await.unwrap();
        assert_eq!(responses.len(), 2);
        assert!(matches!(responses[0], IpcResponse::Progress { .. }));
        assert_eq!(responses[1], IpcResponse::Ok);
    }

    #[tokio::test]
    async fn call_times_out_after_the_per_call_read_timeout() {
        let (mut client_io, mut server_io) = duplex(64 * 1024);
        let client_task = tokio::spawn(async move {
            call_on(
                &mut client_io,
                IpcCommand::EnableProxy,
                Duration::from_millis(30),
            )
            .await
        });
        read_frame(&mut server_io).await.unwrap();
        // The service stays silent past the short timeout.
        let result = client_task.await.unwrap();
        assert!(matches!(result, Err(IpcError::Timeout)));
    }

    #[tokio::test]
    async fn long_timeout_waits_for_a_slow_terminal_response() {
        let (mut client_io, mut server_io) = duplex(64 * 1024);
        let client_task = tokio::spawn(async move {
            call_on(
                &mut client_io,
                IpcCommand::EnableProxy,
                Duration::from_secs(5),
            )
            .await
            .unwrap()
        });
        read_frame(&mut server_io).await.unwrap();
        tokio::time::sleep(Duration::from_millis(80)).await;
        write_frame(
            &mut server_io,
            &serde_json::to_vec(&IpcResponse::Ok).unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(client_task.await.unwrap(), vec![IpcResponse::Ok]);
    }
}
