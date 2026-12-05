use std::sync::OnceLock;
use std::time::Duration;

use proxy_core::{IpcErrorKind, ProxyError, SubscriptionSource};
use tokio::sync::watch;

const USER_AGENT: &str = "fracture-service/1.0";
const CONNECT_TIMEOUT_SECS: u64 = 10;
const FETCH_TIMEOUT_SECS: u64 = 30;
pub(crate) const MAX_SUBSCRIPTION_BYTES: usize = 4 * 1024 * 1024;

static SHARED_SUBSCRIPTION_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

/// Resolves when `cancel` is set or the sender is dropped.
pub async fn wait_cancelled(rx: &mut watch::Receiver<bool>) {
    loop {
        if *rx.borrow() {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

pub fn cancelled_error() -> ProxyError {
    ProxyError::new(
        IpcErrorKind::Internal,
        "engine.cancelled",
        "Operation cancelled by shutdown",
    )
}

/// Fetches raw subscription content. `LocalFile` is rejected — the tray must send [`SubscriptionSource::Inline`].
pub async fn fetch_subscription_content(source: &SubscriptionSource) -> Result<String, ProxyError> {
    match source {
        SubscriptionSource::Url { url } => fetch_url(url).await,
        SubscriptionSource::Inline { body } => {
            if body.trim().is_empty() {
                Err(ProxyError::new(
                    IpcErrorKind::InvalidInput,
                    "subscription.invalid_source",
                    "Subscription source must not be empty",
                ))
            } else {
                Ok(body.clone())
            }
        }
        SubscriptionSource::LocalFile { .. } => Err(local_file_forbidden()),
    }
}

/// Error returned when a client-supplied filesystem path reaches privileged code.
pub fn local_file_forbidden() -> ProxyError {
    ProxyError::with_kind(
        IpcErrorKind::InvalidInput,
        "subscription.local_file_forbidden",
        "Local file paths are not accepted over IPC; the tray must send the file contents",
    )
}

async fn fetch_url(url: &str) -> Result<String, ProxyError> {
    let client = shared_subscription_client()?;

    let mut response = subscription_request(client, url.trim())
        .send()
        .await
        .map_err(|error| request_error(&error))?;

    if !response.status().is_success() {
        return Err(ProxyError::with_debug(
            IpcErrorKind::Internal,
            "subscription.fetch_failed",
            "Failed to download subscription",
            format!("HTTP {}", response.status()),
        ));
    }

    if let Some(len) = response.content_length() {
        if len > u64::try_from(MAX_SUBSCRIPTION_BYTES).unwrap_or(u64::MAX) {
            return Err(ProxyError::with_debug(
                IpcErrorKind::Internal,
                "subscription.too_large",
                "Subscription response exceeded size limit",
                "response limit",
            ));
        }
    }

    let mut body = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|error| request_error(&error))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_SUBSCRIPTION_BYTES {
            return Err(ProxyError::with_debug(
                IpcErrorKind::Internal,
                "subscription.too_large",
                "Subscription response exceeded size limit",
                "response limit",
            ));
        }
        body.extend_from_slice(&chunk);
    }

    String::from_utf8(body).map_err(|_| {
        ProxyError::with_debug(
            IpcErrorKind::Internal,
            "subscription.fetch_failed",
            "Failed to download subscription",
            "invalid utf-8",
        )
    })
}

pub(crate) fn shared_subscription_client() -> Result<&'static reqwest::Client, ProxyError> {
    if let Some(client) = SHARED_SUBSCRIPTION_CLIENT.get() {
        return Ok(client);
    }
    let built = subscription_client()
        .build()
        .map_err(|error| request_error(&error))?;
    Ok(SHARED_SUBSCRIPTION_CLIENT.get_or_init(|| built))
}

pub(crate) fn subscription_client() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .connect_timeout(Duration::from_secs(CONNECT_TIMEOUT_SECS))
        .timeout(Duration::from_secs(FETCH_TIMEOUT_SECS))
        .no_proxy()
}

pub(crate) fn subscription_request(client: &reqwest::Client, url: &str) -> reqwest::RequestBuilder {
    client.get(url).header(
        reqwest::header::ACCEPT,
        "application/json, text/plain;q=0.9, */*;q=0.1",
    )
}

pub(crate) fn request_error(error: &reqwest::Error) -> ProxyError {
    let detail = if error.is_timeout() {
        "timeout"
    } else if error.is_connect() {
        "connect"
    } else if error.is_redirect() {
        "redirect"
    } else if error.is_decode() || error.is_body() {
        "response body"
    } else {
        "request"
    };
    // reqwest Display and Debug can include the request URL and its bearer token.
    ProxyError::with_debug(
        IpcErrorKind::Internal,
        "subscription.fetch_failed",
        "Failed to download subscription",
        detail,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    async fn rejects_local_file_over_ipc() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("sub.txt");
        fs::write(
            &path,
            "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test",
        )
        .expect("write");

        let error = fetch_subscription_content(&SubscriptionSource::LocalFile {
            path: path.to_string_lossy().into_owned(),
        })
        .await
        .expect_err("local file must be rejected");

        assert_eq!(error.code, "subscription.local_file_forbidden");
        assert_eq!(error.kind, IpcErrorKind::InvalidInput);
    }

    #[tokio::test]
    async fn returns_inline_subscription_body() {
        let body = "vless://uuid@example.com:443?type=tcp&security=reality&pbk=abc#test";
        let source = SubscriptionSource::Inline { body: body.into() };

        let content = fetch_subscription_content(&source)
            .await
            .expect("inline body");

        assert_eq!(content, body);
    }

    #[tokio::test]
    async fn transport_error_omits_the_subscription_token() {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            // Once the request arrives, close the connection without a response.
            let mut request = [0; 1024];
            let _ = stream.read(&mut request).await.unwrap();
        });
        let source = SubscriptionSource::Url {
            url: format!("http://{address}/subscription?token=sensitive-example"),
        };

        let error = fetch_subscription_content(&source).await.unwrap_err();
        server.await.unwrap();

        assert_eq!(error.code, "subscription.fetch_failed");
        assert!(!format!("{error:?}").contains("sensitive-example"));
    }
}
