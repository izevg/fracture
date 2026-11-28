//! IPC server helpers for the service side.

use std::future::Future;
use std::sync::Arc;

use proxy_core::{IpcCommand, IpcResponse};
use tokio::io::{AsyncRead, AsyncWrite};

use crate::error::IpcError;
use crate::transport::peer::{
    identify_peer, system_resolver_for_path, ConsoleUserResolver, PeerIdentity,
};
use crate::transport::{
    bind_ipc_listener as bind_platform_listener, PlatformListener, PlatformStream,
};
use crate::wire::protocol::{read_frame, write_frame};

/// Binds the platform IPC listener at the configured endpoint.
pub async fn bind_ipc_listener() -> Result<PlatformListener, IpcError> {
    bind_platform_listener().await
}

/// Sender for live frames (e.g. subscription progress) written before the terminal response.
pub type ProgressSink = tokio::sync::mpsc::UnboundedSender<IpcResponse>;

/// Serves one connection: reads commands and writes response frames until EOF.
pub async fn handle_connection<S, F, Fut>(stream: S, handler: F) -> Result<(), IpcError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Fn(IpcCommand) -> Fut,
    Fut: Future<Output = Vec<IpcResponse>>,
{
    handle_connection_streaming(stream, move |command, _sink| handler(command)).await
}

/// Like [`handle_connection`], but frames sent on the [`ProgressSink`] are written to the
/// client as they are produced, before the handler's returned (terminal) responses.
pub async fn handle_connection_streaming<S, F, Fut>(
    mut stream: S,
    handler: F,
) -> Result<(), IpcError>
where
    S: AsyncRead + AsyncWrite + Unpin,
    F: Fn(IpcCommand, ProgressSink) -> Fut,
    Fut: Future<Output = Vec<IpcResponse>>,
{
    while let Some(payload) = read_command_frame(&mut stream).await? {
        dispatch_frame(&mut stream, &payload, &handler).await?;
    }
    Ok(())
}

async fn read_command_frame<S: AsyncRead + Unpin>(
    stream: &mut S,
) -> Result<Option<Vec<u8>>, IpcError> {
    match read_frame(stream).await {
        Ok(payload) => Ok(Some(payload)),
        Err(error) if error.is_connection_closed() => Ok(None),
        Err(error) => Err(error),
    }
}

async fn dispatch_frame<S, F, Fut>(
    stream: &mut S,
    payload: &[u8],
    handler: F,
) -> Result<(), IpcError>
where
    S: AsyncWrite + Unpin,
    F: FnOnce(IpcCommand, ProgressSink) -> Fut,
    Fut: Future<Output = Vec<IpcResponse>>,
{
    let command: IpcCommand = serde_json::from_slice(payload)?;
    let (sink, mut live) = tokio::sync::mpsc::unbounded_channel();
    let work = handler(command, sink);
    tokio::pin!(work);

    let replies = loop {
        tokio::select! {
            biased;
            Some(frame) = live.recv() => write_response(stream, &frame).await?,
            replies = &mut work => break replies,
        }
    };
    while let Ok(frame) = live.try_recv() {
        write_response(stream, &frame).await?;
    }
    for reply in replies {
        write_response(stream, &reply).await?;
    }

    Ok(())
}

async fn write_response<S: AsyncWrite + Unpin>(
    stream: &mut S,
    response: &IpcResponse,
) -> Result<(), IpcError> {
    write_frame(stream, &serde_json::to_vec(response)?).await
}

/// Accepts connections using an injected [`ConsoleUserResolver`] (tests).
#[doc(hidden)]
pub async fn accept_connections_with_resolver<F, Fut>(
    listener: &PlatformListener,
    resolver: Arc<dyn ConsoleUserResolver>,
    handler: F,
) -> Result<(), IpcError>
where
    F: Fn(IpcCommand, PeerIdentity) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Vec<IpcResponse>> + Send + 'static,
{
    accept_connections_streaming_with_resolver(listener, resolver, move |cmd, peer, _sink| {
        handler(cmd, peer)
    })
    .await
}

/// Accepts connections; the handler may stream frames through the [`ProgressSink`].
pub async fn accept_connections_streaming<F, Fut>(
    listener: &PlatformListener,
    handler: F,
) -> Result<(), IpcError>
where
    F: Fn(IpcCommand, PeerIdentity, ProgressSink) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Vec<IpcResponse>> + Send + 'static,
{
    accept_connections_streaming_with_resolver(
        listener,
        system_resolver_for_path(listener.path()),
        handler,
    )
    .await
}

async fn accept_connections_streaming_with_resolver<F, Fut>(
    listener: &PlatformListener,
    resolver: Arc<dyn ConsoleUserResolver>,
    handler: F,
) -> Result<(), IpcError>
where
    F: Fn(IpcCommand, PeerIdentity, ProgressSink) -> Fut + Clone + Send + 'static,
    Fut: Future<Output = Vec<IpcResponse>> + Send + 'static,
{
    accept_streams(listener, move |stream| {
        let resolver = Arc::clone(&resolver);
        let handler = handler.clone();
        async move { serve_commands(stream, &resolver, handler, None).await }
    })
    .await
}

pub(super) async fn accept_streams<F, Fut>(
    listener: &PlatformListener,
    serve: F,
) -> Result<(), IpcError>
where
    F: Fn(PlatformStream) -> Fut,
    Fut: Future<Output = Result<(), IpcError>> + Send + 'static,
    F: Clone + Send + 'static,
{
    loop {
        let stream = listener.accept().await?;
        tokio::spawn(serve(stream));
    }
}

pub(super) async fn serve_commands<F, Fut>(
    mut stream: PlatformStream,
    resolver: &Arc<dyn ConsoleUserResolver>,
    handler: F,
    mut first: Option<Vec<u8>>,
) -> Result<(), IpcError>
where
    F: Fn(IpcCommand, PeerIdentity, ProgressSink) -> Fut + Clone,
    Fut: Future<Output = Vec<IpcResponse>>,
{
    while let Some(payload) = match first.take() {
        Some(payload) => Some(payload),
        None => read_command_frame(&mut stream).await?,
    } {
        // The Windows pipe reports the sender of the last message read. Resolve
        // that sender before decoding and handling each bounded command frame.
        let peer = identify_peer(&stream, resolver).await;
        let handler = handler.clone();
        dispatch_frame(&mut stream, &payload, move |command, sink| {
            handler(command, peer, sink)
        })
        .await?;
    }
    Ok(())
}

#[cfg(all(windows, test))]
mod windows_tests {
    use super::*;

    #[tokio::test]
    async fn named_pipe_identifies_the_sender_of_each_command() {
        let pipe = format!(r"\\.\pipe\Fracture-auth-frame-{}", std::process::id());
        let listener = PlatformListener::bind(&pipe).unwrap();
        let server = tokio::spawn(async move {
            accept_connections_streaming(&listener, |_command, peer, _sink| async move {
                if peer.uid_or_sid.starts_with("S-1-") && peer.session_id.is_some() {
                    vec![IpcResponse::ok()]
                } else {
                    vec![IpcResponse::err_kind(
                        proxy_core::IpcErrorKind::Unauthorized,
                        "The pipe did not identify the client",
                    )]
                }
            })
            .await
        });
        let mut client = PlatformStream::connect(&pipe).await.unwrap();

        for command in [IpcCommand::GetStatus, IpcCommand::GetConfig] {
            write_frame(&mut client, &serde_json::to_vec(&command).unwrap())
                .await
                .unwrap();
            let payload = read_frame(&mut client).await.unwrap();

            assert_eq!(
                serde_json::from_slice::<IpcResponse>(&payload).unwrap(),
                IpcResponse::Ok
            );
        }
        server.abort();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::duplex;

    #[tokio::test]
    async fn handle_connection_roundtrip() {
        let (client_io, server_io) = duplex(64 * 1024);
        let server_task = tokio::spawn(async move {
            handle_connection(server_io, |command| async move {
                assert_eq!(command, IpcCommand::GetStatus);
                vec![IpcResponse::ok()]
            })
            .await
            .unwrap();
        });

        let mut client = client_io;
        write_frame(
            &mut client,
            &serde_json::to_vec(&IpcCommand::GetStatus).unwrap(),
        )
        .await
        .unwrap();

        let payload = read_frame(&mut client).await.unwrap();
        let response: IpcResponse = serde_json::from_slice(&payload).unwrap();
        assert_eq!(response, IpcResponse::Ok);

        drop(client);
        server_task.await.unwrap();
    }

    /// A Progress frame is on the wire while the handler is still running.
    #[tokio::test]
    async fn progress_frame_reaches_client_before_handler_completes() {
        use proxy_core::{SubscriptionProgress, SubscriptionProgressPhase};
        use std::sync::Mutex;

        let (client_io, server_io) = duplex(64 * 1024);
        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let release_rx = Arc::new(Mutex::new(Some(release_rx)));
        let server_task = tokio::spawn(async move {
            handle_connection_streaming(server_io, move |_command, sink| {
                let release_rx = Arc::clone(&release_rx);
                async move {
                    sink.send(IpcResponse::Progress {
                        progress: SubscriptionProgress {
                            phase: SubscriptionProgressPhase::Downloading,
                            message: None,
                        },
                    })
                    .unwrap();
                    let release = release_rx.lock().unwrap().take().expect("single command");
                    release.await.expect("released");
                    vec![IpcResponse::ok()]
                }
            })
            .await
            .unwrap();
        });

        let mut client = client_io;
        write_frame(
            &mut client,
            &serde_json::to_vec(&IpcCommand::GetStatus).unwrap(),
        )
        .await
        .unwrap();

        // The handler is parked on the oneshot: only the live frame can arrive.
        let first =
            tokio::time::timeout(std::time::Duration::from_secs(2), read_frame(&mut client))
                .await
                .expect("progress must arrive while the handler is still running")
                .unwrap();
        let first: IpcResponse = serde_json::from_slice(&first).unwrap();
        assert!(matches!(first, IpcResponse::Progress { .. }), "{first:?}");

        release_tx.send(()).unwrap();
        let last = read_frame(&mut client).await.unwrap();
        let last: IpcResponse = serde_json::from_slice(&last).unwrap();
        assert_eq!(last, IpcResponse::Ok);

        drop(client);
        server_task.await.unwrap();
    }
}
