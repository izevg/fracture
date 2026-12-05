use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{sleep, timeout};

use super::{page, TvPairingMode, TvPairingReceivedPayload};

const MAX_HEADERS: usize = 16 * 1024;
const MAX_BODY: usize = 4 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 8;
const MAX_CODE_ATTEMPTS: usize = 60;
const READ_TIMEOUT: Duration = Duration::from_secs(10);
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);

pub(super) struct Credentials {
    pub token: String,
    pub code: String,
    pub mode: TvPairingMode,
    pub code_attempts: AtomicUsize,
}

#[derive(Deserialize)]
struct Submission {
    token: Option<String>,
    pairing_code: Option<String>,
    payload_kind: String,
    value: String,
}

#[derive(Clone, Copy)]
enum Failure {
    BadRequest,
    Forbidden,
    NotFound,
    Timeout,
    TooLarge,
    UnsupportedMedia,
    HeaderTooLarge,
    TooManyAttempts,
    Unavailable,
}

impl Failure {
    fn status(self) -> &'static str {
        match self {
            Self::BadRequest => "400 Bad Request",
            Self::Forbidden => "403 Forbidden",
            Self::NotFound => "404 Not Found",
            Self::Timeout => "408 Request Timeout",
            Self::TooLarge => "413 Content Too Large",
            Self::UnsupportedMedia => "415 Unsupported Media Type",
            Self::HeaderTooLarge => "431 Request Header Fields Too Large",
            Self::TooManyAttempts => "429 Too Many Requests",
            Self::Unavailable => "503 Service Unavailable",
        }
    }
}

pub(super) async fn serve(
    listener: TcpListener,
    credentials: Credentials,
    lifetime: Duration,
    mut deliver: impl FnMut(TvPairingReceivedPayload) -> bool + Send,
) {
    let expiry = sleep(lifetime);
    tokio::pin!(expiry);
    let mut clients = JoinSet::new();
    let credentials = Arc::new(credentials);
    loop {
        tokio::select! {
            biased;
            _ = &mut expiry => break,
            Some(result) = clients.join_next(), if !clients.is_empty() => {
                if let Ok(Some((mut socket, payload))) = result {
                    if deliver(payload) {
                        drop(listener);
                        clients.abort_all();
                        respond(&mut socket, "200 OK", "application/json", r#"{"ok":true}"#).await;
                        break;
                    }
                    reject(&mut socket, Failure::Unavailable).await;
                }
            }
            accepted = listener.accept(), if clients.len() < MAX_CONNECTIONS => {
                let Ok((socket, _)) = accepted else { break };
                clients.spawn(connection(socket, credentials.clone()));
            }
        }
    }
}

async fn connection(
    mut socket: TcpStream,
    credentials: Arc<Credentials>,
) -> Option<(TcpStream, TvPairingReceivedPayload)> {
    match timeout(READ_TIMEOUT, read_request(&mut socket, &credentials)).await {
        Ok(Ok(Request::Page(token))) => {
            let html = page::render(
                credentials.mode,
                token.then_some(credentials.token.as_str()),
            );
            respond(&mut socket, "200 OK", "text/html; charset=utf-8", &html).await;
        }
        Ok(Ok(Request::Submit(payload))) => return Some((socket, payload)),
        Ok(Err(error)) => reject(&mut socket, error).await,
        Err(_) => reject(&mut socket, Failure::Timeout).await,
    }
    None
}

enum Request {
    Page(bool),
    Submit(TvPairingReceivedPayload),
}

async fn read_request(socket: &mut TcpStream, auth: &Credentials) -> Result<Request, Failure> {
    let (mut buffer, end) = read_headers(socket).await?;
    let headers = std::str::from_utf8(&buffer[..end]).map_err(|_| Failure::BadRequest)?;
    let mut headers = headers.split("\r\n");
    let mut line = headers.next().ok_or(Failure::BadRequest)?.split(' ');
    let method = line.next().ok_or(Failure::BadRequest)?;
    let path = line.next().ok_or(Failure::BadRequest)?;
    if line.next() != Some("HTTP/1.1") || line.next().is_some() {
        return Err(Failure::BadRequest);
    }

    let mut length = None;
    let mut json = false;
    for header in headers {
        let (name, value) = header.split_once(':').ok_or(Failure::BadRequest)?;
        if name.eq_ignore_ascii_case("transfer-encoding") {
            return Err(Failure::BadRequest);
        }
        if name.eq_ignore_ascii_case("content-length") {
            let digits = value.trim();
            if length.is_some()
                || digits.is_empty()
                || !digits.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(Failure::BadRequest);
            }
            length = Some(digits.parse::<usize>().map_err(|_| Failure::TooLarge)?);
        }
        if name.eq_ignore_ascii_case("content-type") {
            json = value.split(';').next().is_some_and(|media_type| {
                media_type.trim().eq_ignore_ascii_case("application/json")
            });
        }
    }

    let length = length.unwrap_or(0);
    if length > MAX_BODY {
        return Err(Failure::TooLarge);
    }
    match (method, path) {
        ("GET", "/pair") if length == 0 => Ok(Request::Page(false)),
        ("GET", path) if length == 0 && path.starts_with("/pair?t=") => {
            let token = &path["/pair?t=".len()..];
            if !matches_secret(token, &auth.token) {
                return Err(Failure::Forbidden);
            }
            Ok(Request::Page(true))
        }
        ("POST", "/api/submit") => {
            if !json {
                return Err(Failure::UnsupportedMedia);
            }
            let start = end + 4;
            let buffered = (buffer.len() - start).min(length);
            buffer.copy_within(start..start + buffered, 0);
            buffer.resize(length, 0);
            socket
                .read_exact(&mut buffer[buffered..])
                .await
                .map_err(|_| Failure::BadRequest)?;
            parse_submission(&buffer, auth).map(Request::Submit)
        }
        _ => Err(Failure::NotFound),
    }
}

async fn read_headers(socket: &mut TcpStream) -> Result<(Vec<u8>, usize), Failure> {
    let mut buffer = Vec::<u8>::new();
    let mut chunk = [0; 2048];
    loop {
        let previous = buffer.len();
        let count = socket
            .read(&mut chunk)
            .await
            .map_err(|_| Failure::BadRequest)?;
        if count == 0 {
            return Err(Failure::BadRequest);
        }
        buffer.extend_from_slice(&chunk[..count]);
        let search_from = previous.saturating_sub(3);
        if let Some(offset) = buffer[search_from..]
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
        {
            let end = search_from + offset;
            return if end + 4 <= MAX_HEADERS {
                Ok((buffer, end))
            } else {
                Err(Failure::HeaderTooLarge)
            };
        }
        if buffer.len() >= MAX_HEADERS {
            return Err(Failure::HeaderTooLarge);
        }
    }
}

fn parse_submission(body: &[u8], auth: &Credentials) -> Result<TvPairingReceivedPayload, Failure> {
    let submission: Submission = serde_json::from_slice(body).map_err(|_| Failure::BadRequest)?;
    let token_ok = submission
        .token
        .is_some_and(|token| matches_secret(&token, &auth.token));
    if !token_ok {
        let code = submission.pairing_code.ok_or(Failure::Forbidden)?;
        // Bound guessing of the shorter manual code independently of QR token use.
        if auth.code_attempts.fetch_add(1, Ordering::Relaxed) >= MAX_CODE_ATTEMPTS {
            return Err(Failure::TooManyAttempts);
        }
        if !matches_secret(&code, &auth.code) {
            return Err(Failure::Forbidden);
        }
    }
    let valid_kind = match auth.mode {
        TvPairingMode::Subscription => matches!(submission.payload_kind.as_str(), "url" | "body"),
        TvPairingMode::VkAuth => submission.payload_kind == "vk_token",
    };
    let value = submission.value.trim();
    if !valid_kind || value.is_empty() {
        return Err(Failure::BadRequest);
    }
    Ok(TvPairingReceivedPayload {
        mode: auth.mode,
        payload_kind: submission.payload_kind,
        value: value.to_owned(),
    })
}

fn matches_secret(candidate: &str, secret: &str) -> bool {
    if candidate.len() != secret.len() {
        return false;
    }
    let mut difference = 0;
    for (candidate, expected) in candidate.bytes().zip(secret.bytes()) {
        difference = std::hint::black_box(difference | (candidate ^ expected));
    }
    difference == 0
}

async fn reject(socket: &mut TcpStream, error: Failure) {
    respond(
        socket,
        error.status(),
        "application/json",
        r#"{"ok":false}"#,
    )
    .await;
}

async fn respond(socket: &mut TcpStream, status: &str, content_type: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\n\
         Connection: close\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\n\
         X-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; \
         style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; \
         frame-ancestors 'none'; base-uri 'none'; form-action 'none'\r\n\r\n",
        body.len()
    );
    let _ = timeout(WRITE_TIMEOUT, async {
        socket.write_all(head.as_bytes()).await?;
        socket.write_all(body.as_bytes()).await?;
        socket.shutdown().await
    })
    .await;
}
