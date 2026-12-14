//! Length-prefixed JSON frame encoding and decoding.

use std::time::Duration;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::error::IpcError;

/// Maximum allowed frame body size (1 MiB).
pub const MAX_FRAME_SIZE: usize = 1024 * 1024;

/// Upper bound for a single `read_frame` (length prefix + body).
pub const READ_FRAME_TIMEOUT: Duration = Duration::from_secs(15);

/// Upper bound for a single `write_frame` (`write_all` + `flush`).
pub const WRITE_FRAME_TIMEOUT: Duration = READ_FRAME_TIMEOUT;

/// Encodes a frame: 4-byte big-endian length + payload.
pub fn encode_frame(payload: &[u8]) -> Result<Vec<u8>, IpcError> {
    if payload.len() > MAX_FRAME_SIZE {
        return Err(IpcError::FrameTooLarge {
            declared: payload.len() as u32,
            max: MAX_FRAME_SIZE,
        });
    }

    let mut frame = Vec::with_capacity(4 + payload.len());
    frame.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    frame.extend_from_slice(payload);
    Ok(frame)
}

/// Decodes a complete in-memory frame buffer into the payload slice.
pub fn decode_frame(buffer: &[u8]) -> Result<&[u8], IpcError> {
    if buffer.len() < 4 {
        return Err(IpcError::InvalidFrame(
            "buffer shorter than length prefix".into(),
        ));
    }

    let declared = u32::from_be_bytes([buffer[0], buffer[1], buffer[2], buffer[3]]) as usize;
    if declared > MAX_FRAME_SIZE {
        return Err(IpcError::FrameTooLarge {
            declared: declared as u32,
            max: MAX_FRAME_SIZE,
        });
    }

    if buffer.len() < 4 + declared {
        return Err(IpcError::InvalidFrame(format!(
            "buffer length {} is shorter than declared frame body {}",
            buffer.len(),
            declared
        )));
    }

    Ok(&buffer[4..4 + declared])
}

/// Reads one length-prefixed frame from an async reader.
pub async fn read_frame<R>(reader: &mut R) -> Result<Vec<u8>, IpcError>
where
    R: AsyncRead + Unpin,
{
    read_frame_with_timeout(reader, READ_FRAME_TIMEOUT).await
}

/// Same as [`read_frame`] with an explicit timeout (tests / specialized callers).
pub async fn read_frame_with_timeout<R>(
    reader: &mut R,
    timeout: Duration,
) -> Result<Vec<u8>, IpcError>
where
    R: AsyncRead + Unpin,
{
    match tokio::time::timeout(timeout, read_frame_inner(reader)).await {
        Ok(result) => result,
        Err(_) => Err(IpcError::Timeout),
    }
}

async fn read_frame_inner<R>(reader: &mut R) -> Result<Vec<u8>, IpcError>
where
    R: AsyncRead + Unpin,
{
    let mut length_buf = [0u8; 4];
    match reader.read_exact(&mut length_buf).await {
        Ok(_) => {}
        Err(err) if err.kind() == std::io::ErrorKind::UnexpectedEof => {
            return Err(IpcError::ConnectionClosed);
        }
        Err(err) => return Err(IpcError::Io(err)),
    }

    let declared = u32::from_be_bytes(length_buf) as usize;
    if declared > MAX_FRAME_SIZE {
        return Err(IpcError::FrameTooLarge {
            declared: declared as u32,
            max: MAX_FRAME_SIZE,
        });
    }

    let mut payload = vec![0u8; declared];
    reader.read_exact(&mut payload).await?;
    Ok(payload)
}

/// Writes one length-prefixed frame to an async writer within [`WRITE_FRAME_TIMEOUT`].
pub async fn write_frame<W>(writer: &mut W, payload: &[u8]) -> Result<(), IpcError>
where
    W: AsyncWrite + Unpin,
{
    write_frame_with_timeout(writer, payload, WRITE_FRAME_TIMEOUT).await
}

/// Same as [`write_frame`] with an explicit write timeout.
pub async fn write_frame_with_timeout<W>(
    writer: &mut W,
    payload: &[u8],
    timeout: Duration,
) -> Result<(), IpcError>
where
    W: AsyncWrite + Unpin,
{
    let frame = encode_frame(payload)?;
    match tokio::time::timeout(timeout, async {
        writer.write_all(&frame).await?;
        writer.flush().await?;
        Ok::<(), IpcError>(())
    })
    .await
    {
        Ok(result) => result,
        Err(_) => Err(IpcError::Timeout),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proxy_core::IpcCommand;

    #[test]
    fn encode_decode_roundtrip() {
        let payload = br#"{"command":"get_status"}"#;
        let frame = encode_frame(payload).unwrap();
        assert_eq!(&frame[..4], &(payload.len() as u32).to_be_bytes());
        assert_eq!(decode_frame(&frame).unwrap(), payload);
    }

    #[test]
    fn reject_oversized_encode() {
        let payload = vec![0u8; MAX_FRAME_SIZE + 1];
        let err = encode_frame(&payload).unwrap_err();
        assert!(matches!(err, IpcError::FrameTooLarge { .. }));
    }

    #[test]
    fn reject_oversized_decode_length_prefix() {
        let declared = (MAX_FRAME_SIZE + 1) as u32;
        let mut frame = declared.to_be_bytes().to_vec();
        frame.extend_from_slice(&[0u8; 8]);
        let err = decode_frame(&frame).unwrap_err();
        assert!(matches!(err, IpcError::FrameTooLarge { .. }));
    }

    #[test]
    fn reject_truncated_buffer() {
        let err = decode_frame(&[0, 0, 0, 5, 1, 2]).unwrap_err();
        assert!(matches!(err, IpcError::InvalidFrame(_)));
    }

    #[tokio::test]
    async fn duplex_roundtrip_command_frame() {
        let command = IpcCommand::GetStatus;
        let payload = serde_json::to_vec(&command).unwrap();

        let (mut client, mut server) = tokio::io::duplex(64 * 1024);
        write_frame(&mut client, &payload).await.unwrap();

        let received = read_frame(&mut server).await.unwrap();
        let decoded: IpcCommand = serde_json::from_slice(&received).unwrap();
        assert_eq!(decoded, command);
    }

    #[tokio::test]
    async fn read_frame_times_out_when_peer_silent() {
        // Arrange — peer never writes; short timeout keeps CI fast
        let (mut client, _server) = tokio::io::duplex(64);

        // Act
        let err = read_frame_with_timeout(&mut client, Duration::from_millis(20))
            .await
            .expect_err("expected timeout");

        // Assert — falsifies hung read without Timeout
        assert!(matches!(err, IpcError::Timeout));
    }

    #[tokio::test]
    async fn write_frame_times_out_when_peer_stops_reading() {
        // Arrange — tiny duplex buffer (16 bytes) and a silent reader that never drains it
        let (mut writer, _silent_reader) = tokio::io::duplex(16);
        let payload = vec![b'x'; 256];

        // Act
        let err = write_frame_with_timeout(&mut writer, &payload, Duration::from_millis(20))
            .await
            .expect_err("stalled write must time out");

        // Assert
        assert!(matches!(err, IpcError::Timeout));
    }

    struct FlushStallWriter;

    impl AsyncWrite for FlushStallWriter {
        fn poll_write(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
            buf: &[u8],
        ) -> std::task::Poll<Result<usize, std::io::Error>> {
            std::task::Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            std::task::Poll::Pending
        }

        fn poll_shutdown(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), std::io::Error>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test(start_paused = true)]
    async fn public_write_frame_times_out_when_flush_stalls() {
        let mut writer = FlushStallWriter;

        let err = write_frame(&mut writer, br#"{"command":"get_status"}"#)
            .await
            .expect_err("stalled flush must trigger WRITE_FRAME_TIMEOUT");

        assert!(matches!(err, IpcError::Timeout));
    }
}
