//! The Linux desktop proxy process uses a private, long-lived session on the IPC socket.

use std::future::Future;
use std::io;
use std::path::Path;
use std::sync::Arc;

use proxy_core::consts::service::DESKTOP_PROXY_VERSION;
use proxy_core::state::desktop_proxy::{
    DesktopProxyAttach, DesktopProxyCommand, DesktopProxyRegistration, DesktopProxyResult,
};
use proxy_core::{IpcCommand, IpcResponse};
use serde::{de::DeserializeOwned, Serialize};
use tokio::io::AsyncReadExt;

use crate::transport::peer::{identify_peer, system_resolver_for_path};
use crate::{IpcError, PeerIdentity, PlatformListener, PlatformStream, ProgressSink};

use super::protocol::{read_frame, write_frame, READ_FRAME_TIMEOUT};
use super::server::{accept_streams, serve_commands};

/// Accepts the same tray requests as the ordinary server plus an initial desktop proxy attach.
pub async fn accept_connections<F, Fut, S, Session>(
    listener: &PlatformListener,
    handler: F,
    session: S,
) -> Result<(), IpcError>
where
    F: Fn(IpcCommand, PeerIdentity, ProgressSink) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Vec<IpcResponse>> + Send + 'static,
    S: Fn(PendingDesktopProxy) -> Session + Clone + Send + 'static,
    Session: Future<Output = ()> + Send + 'static,
{
    let resolver = system_resolver_for_path(listener.path());
    accept_streams(listener, move |mut stream| {
        let resolver = Arc::clone(&resolver);
        let handler = handler.clone();
        let session = session.clone();
        async move {
            let first = read_frame(&mut stream).await?;
            if let Ok(DesktopProxyAttach::DesktopProxySession { version }) =
                serde_json::from_slice(&first)
            {
                let peer = identify_peer(&stream, &resolver).await;
                if peer.is_console_user && version == DESKTOP_PROXY_VERSION {
                    if let Ok(uid @ 1..) = peer.uid_or_sid.parse::<u32>() {
                        session(PendingDesktopProxy { uid, stream }).await;
                        return Ok(());
                    }
                }
                return send(&mut stream, &DesktopProxyRegistration::Rejected).await;
            }
            serve_commands(stream, &resolver, handler, Some(first)).await
        }
    })
    .await
}

pub struct PendingDesktopProxy {
    uid: u32,
    stream: PlatformStream,
}

impl PendingDesktopProxy {
    pub fn uid(&self) -> u32 {
        self.uid
    }

    pub async fn accept(mut self) -> Result<DesktopProxyServer, IpcError> {
        send(&mut self.stream, &DesktopProxyRegistration::Accepted).await?;
        Ok(DesktopProxyServer {
            stream: self.stream,
        })
    }

    pub async fn reject(mut self) -> Result<(), IpcError> {
        send(&mut self.stream, &DesktopProxyRegistration::Rejected).await
    }
}

/// The system service's side of an authenticated user-session connection.
pub struct DesktopProxyServer {
    stream: PlatformStream,
}

impl DesktopProxyServer {
    /// Sends one operation and checks that the reply corresponds to it.
    /// The owner closes the connection on an error.
    pub async fn request(
        &mut self,
        command: DesktopProxyCommand,
    ) -> Result<DesktopProxyResult, IpcError> {
        send(&mut self.stream, &command).await?;
        let response = receive(&mut self.stream).await?;
        match (&command, response) {
            (_, DesktopProxyResult::Failed)
            | (DesktopProxyCommand::Apply { .. }, DesktopProxyResult::Applied)
            | (DesktopProxyCommand::Restore, DesktopProxyResult::Restored) => Ok(response),
            _ => Err(IpcError::InvalidFrame(
                "desktop proxy acknowledgement does not match command".into(),
            )),
        }
    }

    /// Waits without an idle timeout. Call only between operations. It is safe to
    /// cancel while pending. A received byte outside an exchange is a protocol error.
    pub async fn wait_for_disconnect(&mut self) -> Result<(), IpcError> {
        match self.stream.read_u8().await {
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => Ok(()),
            Err(error) => Err(error.into()),
            Ok(_) => Err(IpcError::InvalidFrame(
                "unexpected desktop proxy frame".into(),
            )),
        }
    }
}

/// The desktop process's side of a connection to the root system service.
pub struct DesktopProxyClient {
    stream: PlatformStream,
}

impl DesktopProxyClient {
    pub async fn connect_to(path: impl AsRef<Path>) -> Result<Self, IpcError> {
        let mut stream = PlatformStream::connect(path).await?;
        if stream.peer_uid()? != 0 {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        let attach = DesktopProxyAttach::DesktopProxySession {
            version: DESKTOP_PROXY_VERSION,
        };
        send(&mut stream, &attach).await?;
        match receive(&mut stream).await? {
            DesktopProxyRegistration::Accepted => Ok(Self { stream }),
            DesktopProxyRegistration::Rejected => {
                Err(io::Error::from(io::ErrorKind::PermissionDenied).into())
            }
        }
    }

    /// Idle time is unbounded. After the first byte of a command the normal
    /// length-prefixed frame timeout applies.
    pub async fn next_command(&mut self) -> Result<DesktopProxyCommand, IpcError> {
        let first = match self.stream.read_u8().await {
            Ok(byte) => byte,
            Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(IpcError::ConnectionClosed)
            }
            Err(error) => return Err(error.into()),
        };
        let prefix = [first];
        let mut frame = prefix.as_slice().chain(&mut self.stream);
        Ok(serde_json::from_slice(&read_frame(&mut frame).await?)?)
    }

    pub async fn reply(&mut self, result: DesktopProxyResult) -> Result<(), IpcError> {
        send(&mut self.stream, &result).await
    }
}

async fn send<T: Serialize>(stream: &mut PlatformStream, value: &T) -> Result<(), IpcError> {
    let bytes = serde_json::to_vec(value)?;
    tokio::time::timeout(READ_FRAME_TIMEOUT, write_frame(stream, &bytes))
        .await
        .map_err(|_| IpcError::Timeout)?
}

async fn receive<T: DeserializeOwned>(stream: &mut PlatformStream) -> Result<T, IpcError> {
    Ok(serde_json::from_slice(&read_frame(stream).await?)?)
}
