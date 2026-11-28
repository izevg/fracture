//! Local SOCKS5 (user/pass) relay and scripted HTTP origin for runner tests.

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const USER: &str = "probe-user";
pub const PASS: &str = "probe-pass";

/// How the scripted origin answers `GET /<name>`.
#[derive(Clone, Copy)]
pub enum Reply {
    /// Status line, then `body_len` bytes.
    Full { status: u16, body_len: usize },
    /// Declares `declared` bytes, sends `sent`, then closes.
    Short { declared: usize, sent: usize },
    /// Accepts and never answers.
    Silent,
}

pub async fn spawn_origin(reply: Reply) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("origin bind");
    let port = listener.local_addr().expect("origin addr").port();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf).await;
                match reply {
                    Reply::Silent => std::future::pending::<()>().await,
                    Reply::Full { status, body_len } => {
                        let head = format!(
                            "HTTP/1.1 {status} X\r\nContent-Length: {body_len}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&vec![b'x'; body_len]).await;
                    }
                    Reply::Short { declared, sent } => {
                        let head = format!(
                            "HTTP/1.1 200 X\r\nContent-Length: {declared}\r\nConnection: close\r\n\r\n"
                        );
                        let _ = stream.write_all(head.as_bytes()).await;
                        let _ = stream.write_all(&vec![b'x'; sent]).await;
                    }
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    port
}

/// Starts a SOCKS5 relay that requires [`USER`]/[`PASS`]; returns its port.
pub async fn spawn_socks() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("socks bind");
    let port = listener.local_addr().expect("socks addr").port();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let _ = serve(stream).await;
            });
        }
    });
    port
}

async fn serve(mut client: TcpStream) -> std::io::Result<()> {
    let mut head = [0u8; 2];
    client.read_exact(&mut head).await?;
    let mut methods = vec![0u8; usize::from(head[1])];
    client.read_exact(&mut methods).await?;
    client.write_all(&[5, 2]).await?;

    let mut ver = [0u8; 2];
    client.read_exact(&mut ver).await?;
    let mut user = vec![0u8; usize::from(ver[1])];
    client.read_exact(&mut user).await?;
    let mut plen = [0u8; 1];
    client.read_exact(&mut plen).await?;
    let mut pass = vec![0u8; usize::from(plen[0])];
    client.read_exact(&mut pass).await?;
    if user != USER.as_bytes() || pass != PASS.as_bytes() {
        client.write_all(&[1, 1]).await?;
        return Ok(());
    }
    client.write_all(&[1, 0]).await?;

    let mut request = [0u8; 4];
    client.read_exact(&mut request).await?;
    let host = match request[3] {
        1 => {
            let mut ip = [0u8; 4];
            client.read_exact(&mut ip).await?;
            std::net::Ipv4Addr::from(ip).to_string()
        }
        3 => {
            let mut len = [0u8; 1];
            client.read_exact(&mut len).await?;
            let mut name = vec![0u8; usize::from(len[0])];
            client.read_exact(&mut name).await?;
            String::from_utf8_lossy(&name).into_owned()
        }
        _ => return Ok(()),
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await?;
    let mut upstream = TcpStream::connect((host.as_str(), u16::from_be_bytes(port))).await?;
    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    tokio::io::copy_bidirectional(&mut client, &mut upstream).await?;
    Ok(())
}
