use std::path::Path;
use std::time::{Duration, Instant};

use reqwest::{redirect, Client, Proxy, Response, StatusCode, Url};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter};
use tokio::io::AsyncWriteExt;

use proxy_core::update::{DesktopUpdateError as Error, UpdateProgressEvent};

use super::release::{
    Asset, GithubRelease, Release, SignedManifest, GITHUB_REPOSITORY, MANIFEST_NAME,
    MAX_METADATA_BYTES, MAX_SIGNATURE_BYTES, SIGNATURE_NAME,
};

const METADATA_TIMEOUT: Duration = Duration::from_secs(20);
const PACKAGE_TIMEOUT: Duration = Duration::from_secs(600);
const PROGRESS_INTERVAL: Duration = Duration::from_millis(100);

pub(super) fn progress(phase: &str, downloaded_bytes: u64, total: u64) -> UpdateProgressEvent {
    UpdateProgressEvent {
        phase: phase.to_owned(),
        downloaded_bytes,
        total_bytes: Some(total),
        percent: Some((downloaded_bytes.saturating_mul(100) / total.max(1)).min(100) as u8),
    }
}

pub(super) fn emit_progress(app: &AppHandle, event: UpdateProgressEvent) {
    if let Err(error) = app.emit("desktop-update-progress", event) {
        log::warn!("[fracture] Could not emit update progress: {error}");
    }
}

pub(super) fn client(local_proxy: Option<u16>) -> Result<Client, Error> {
    let mut builder = Client::builder()
        .https_only(true)
        .user_agent(concat!("Fracture/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(10))
        .redirect(redirect::Policy::custom(|attempt| {
            if attempt.previous().len() < 5 && allowed_redirect(attempt.url()) {
                attempt.follow()
            } else {
                attempt.error("unexpected release redirect")
            }
        }));
    if let Some(port) = local_proxy {
        let host = proxy_core::consts::net::LOOPBACK_HOST;
        let proxy = Proxy::all(format!("http://{host}:{port}")).map_err(network_error)?;
        builder = builder.proxy(proxy);
    }
    builder.build().map_err(network_error)
}

fn allowed_redirect(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none()
        && matches!(
            url.host_str(),
            Some(
                "github.com"
                    | "release-assets.githubusercontent.com"
                    | "objects.githubusercontent.com"
            )
        )
}

pub(super) async fn latest(client: &Client) -> Result<Option<GithubRelease>, Error> {
    let url = format!("https://api.github.com/repos/{GITHUB_REPOSITORY}/releases/latest");
    let response = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .timeout(METADATA_TIMEOUT)
        .send()
        .await
        .map_err(network_error)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let bytes = checked_bytes(response, MAX_METADATA_BYTES).await?;
    serde_json::from_slice(&bytes)
        .map(Some)
        .map_err(|_| Error::InvalidRelease)
}

pub(super) async fn manifest(
    client: &Client,
    release: &Release,
) -> Result<Option<SignedManifest>, Error> {
    let response = client
        .get(release.asset_url(MANIFEST_NAME))
        .timeout(METADATA_TIMEOUT)
        .send()
        .await
        .map_err(network_error)?;
    if response.status() == StatusCode::NOT_FOUND {
        return Ok(None);
    }
    let json = checked_bytes(response, MAX_METADATA_BYTES).await?;
    let response = client
        .get(release.asset_url(SIGNATURE_NAME))
        .timeout(METADATA_TIMEOUT)
        .send()
        .await
        .map_err(network_error)?;
    let signature = checked_bytes(response, MAX_SIGNATURE_BYTES).await?;
    Ok(Some(SignedManifest { json, signature }))
}

async fn checked_bytes(response: Response, max: usize) -> Result<Vec<u8>, Error> {
    let mut response = response.error_for_status().map_err(network_error)?;
    let mut result = Vec::new();
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(Error::InvalidRelease);
    }
    while let Some(bytes) = response.chunk().await.map_err(network_error)? {
        if bytes.len() > max - result.len() {
            return Err(Error::InvalidRelease);
        }
        result.extend_from_slice(&bytes);
    }
    Ok(result)
}

pub(super) async fn download(
    client: &Client,
    release: &Release,
    asset: &Asset,
    path: &Path,
    mut report: impl FnMut(UpdateProgressEvent) + Send,
) -> Result<(), Error> {
    report(progress("downloading", 0, asset.size));
    let mut response = client
        .get(release.asset_url(&asset.name))
        .timeout(PACKAGE_TIMEOUT)
        .send()
        .await
        .and_then(Response::error_for_status)
        .map_err(network_error)?;
    if response
        .content_length()
        .is_some_and(|length| length != asset.size)
    {
        return Err(Error::InvalidAsset);
    }

    let mut file = tokio::fs::File::create_new(path)
        .await
        .map_err(|_| Error::InstallFailed)?;
    let mut size = 0;
    let mut hasher = Sha256::new();
    let mut last_reported = Instant::now();
    let mut last_percent = 0;
    while let Some(bytes) = response.chunk().await.map_err(network_error)? {
        size += bytes.len() as u64;
        if size > asset.size {
            return Err(Error::InvalidAsset);
        }
        hasher.update(&bytes);
        file.write_all(&bytes)
            .await
            .map_err(|_| Error::InstallFailed)?;
        let percent = size * 100 / asset.size;
        if percent > last_percent || last_reported.elapsed() >= PROGRESS_INTERVAL {
            report(progress("downloading", size, asset.size));
            last_percent = percent;
            last_reported = Instant::now();
        }
    }
    report(progress("verifying", size, asset.size));
    asset.validate(size, hasher)?;
    file.sync_all().await.map_err(|_| Error::InstallFailed)
}

fn network_error(error: reqwest::Error) -> Error {
    // The response URL can contain signed, short-lived CDN credentials.
    log::warn!(
        "[fracture] GitHub release request failed: {}",
        error.without_url()
    );
    Error::Network
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn loopback_proxy_receives_https_connect_for_the_release_host() {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let client = client(Some(listener.local_addr().unwrap().port())).unwrap();

        let proxy_request = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut line = String::new();
            socket.read_line(&mut line).await.unwrap();
            socket
                .get_mut()
                .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                .await
                .unwrap();
            line
        };
        let request = client
            .get("https://updates.invalid/package")
            .timeout(Duration::from_secs(2))
            .send();
        let (line, response) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(proxy_request, request)
        })
        .await
        .unwrap();

        assert_eq!(line, "CONNECT updates.invalid:443 HTTP/1.1\r\n");
        assert!(response.is_err());
    }

    #[test]
    fn redirects_stay_on_https_github_asset_hosts() {
        for (url, expected) in [
            ("https://github.com/izevg/fracture/releases/latest", true),
            ("https://release-assets.githubusercontent.com/file", true),
            ("https://objects.githubusercontent.com/file", true),
            ("http://release-assets.githubusercontent.com/file", false),
            ("https://github.com:8443/file", false),
            ("https://name@github.com/file", false),
            ("https://github.com.example.net/file", false),
        ] {
            assert_eq!(
                allowed_redirect(&Url::parse(url).unwrap()),
                expected,
                "{url}"
            );
        }
    }
}
