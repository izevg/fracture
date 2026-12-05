//! One probe request: status check, plus a counted body read for the bulk target.

use std::error::Error as _;
use std::time::{Duration, Instant};

use proxy_core::xray::connect::{ProbeErrorKind, ProbeTarget, ProbeTargetKind, TargetResult};

use crate::{ProbeEndpoint, ProbeError};

pub(crate) fn build_client(
    endpoint: &ProbeEndpoint,
    target_timeout: Duration,
) -> Result<reqwest::Client, ProbeError> {
    Ok(reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(endpoint.proxy_url())?)
        // 3xx is a reachable answer; following it would test a different host.
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(target_timeout)
        .timeout(target_timeout)
        .pool_max_idle_per_host(0)
        .build()?)
}

fn failed(target: &ProbeTarget, kind: ProbeErrorKind, started: Instant) -> TargetResult {
    TargetResult {
        url: target.url.to_string(),
        ok: false,
        status: None,
        bytes: 0,
        elapsed_ms: elapsed_ms(started),
        transfer_ms: None,
        error_kind: Some(kind),
    }
}

fn elapsed_ms(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX)
}

/// Walks the error chain for an `io::Error` of the given kind.
fn io_kind(error: &reqwest::Error) -> Option<std::io::ErrorKind> {
    let mut source = error.source();
    while let Some(err) = source {
        if let Some(io) = err.downcast_ref::<std::io::Error>() {
            return Some(io.kind());
        }
        source = err.source();
    }
    None
}

/// reqwest exposes no typed TLS error, so the chain text is the only signal; it
/// maps to a typed [`ProbeErrorKind`] here and never leaves this crate.
fn chain_mentions_tls(error: &reqwest::Error) -> bool {
    let mut source = error.source();
    while let Some(err) = source {
        let text = err.to_string().to_ascii_lowercase();
        if ["tls", "certificate", "handshake", "rustls"]
            .iter()
            .any(|needle| text.contains(needle))
        {
            return true;
        }
        source = err.source();
    }
    false
}

pub(crate) fn classify(error: &reqwest::Error) -> ProbeErrorKind {
    if error.is_timeout() {
        return if error.is_connect() {
            ProbeErrorKind::DialTimeout
        } else {
            ProbeErrorKind::ReadTimeout
        };
    }
    if chain_mentions_tls(error) {
        return ProbeErrorKind::TlsFailed;
    }
    if error.is_connect() {
        return match io_kind(error) {
            Some(std::io::ErrorKind::TimedOut) => ProbeErrorKind::DialTimeout,
            _ => ProbeErrorKind::ProxyRefused,
        };
    }
    if error.is_body() || error.is_decode() {
        return ProbeErrorKind::ShortRead;
    }
    ProbeErrorKind::Other
}

pub(crate) async fn probe_target(client: &reqwest::Client, target: &ProbeTarget) -> TargetResult {
    let started = Instant::now();
    // A bulk target without a byte floor would "pass" without reading the body,
    // defeating the DPI freeze-after-N-KB check: reject before any I/O.
    if target.kind == ProbeTargetKind::Bulk && target.min_bytes.is_none() {
        return failed(target, ProbeErrorKind::Other, started);
    }
    let response = match client.get(target.url).send().await {
        Ok(response) => response,
        Err(error) => return failed(target, classify(&error), started),
    };
    let status = response.status().as_u16();
    if target
        .expect_status
        .is_some_and(|expected| expected != status)
    {
        return TargetResult {
            status: Some(status),
            ..failed(target, ProbeErrorKind::HttpStatus, started)
        };
    }
    let (bytes, transfer_ms, error_kind) = match (target.kind, target.min_bytes) {
        (ProbeTargetKind::Bulk, Some(min)) => {
            let transfer_started = Instant::now();
            let (bytes, error_kind) = read_at_least(response, min).await;
            let body_ms = error_kind
                .is_none()
                .then(|| elapsed_ms(transfer_started).max(1));
            (bytes, body_ms, error_kind)
        }
        _ => (0, None, None),
    };
    TargetResult {
        url: target.url.to_string(),
        ok: error_kind.is_none(),
        status: Some(status),
        bytes,
        elapsed_ms: elapsed_ms(started),
        transfer_ms,
        error_kind,
    }
}

/// Streams a sustained bulk download for throughput measurement, stopping cleanly
/// once either `max_bytes` arrived or `stream_budget` elapsed after response headers.
pub(crate) async fn probe_bulk_sustained(
    client: &reqwest::Client,
    url: &'static str,
    max_bytes: u64,
    min_bytes: u64,
    stream_budget: Duration,
) -> Option<TargetResult> {
    let started = Instant::now();
    let mut response = client.get(url).send().await.ok()?;
    let status = response.status().as_u16();
    if status != 200 {
        return None;
    }
    let transfer_started = Instant::now();
    let deadline = tokio::time::Instant::now() + stream_budget;
    let mut total: u64 = 0;
    loop {
        match tokio::time::timeout_at(deadline, response.chunk()).await {
            Ok(Ok(Some(chunk))) => {
                total = total.saturating_add(chunk.len() as u64);
                if total >= max_bytes {
                    break;
                }
            }
            Ok(Ok(None)) => break,
            Ok(Err(_)) => return None,
            Err(_) => break,
        }
    }
    if total < min_bytes {
        return None;
    }
    let body_ms = elapsed_ms(transfer_started).max(1);
    Some(TargetResult {
        url: url.to_string(),
        ok: true,
        status: Some(status),
        bytes: total,
        elapsed_ms: elapsed_ms(started),
        transfer_ms: Some(body_ms),
        error_kind: None,
    })
}

/// Streams the body until `min` bytes arrived. A stall maps to `ReadTimeout`
/// (the DPI freeze-after-N-KB signature), an early end to `ShortRead`.
async fn read_at_least(mut response: reqwest::Response, min: u64) -> (u64, Option<ProbeErrorKind>) {
    let mut total: u64 = 0;
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) => {
                total += chunk.len() as u64;
                if total >= min {
                    return (total, None);
                }
            }
            Ok(None) => return (total, Some(ProbeErrorKind::ShortRead)),
            Err(error) if error.is_timeout() => return (total, Some(ProbeErrorKind::ReadTimeout)),
            Err(_) => return (total, Some(ProbeErrorKind::ShortRead)),
        }
    }
}

pub(crate) fn client_failure(target: &ProbeTarget) -> TargetResult {
    failed(target, ProbeErrorKind::Other, Instant::now())
}

pub(crate) fn timed_out(target: &ProbeTarget) -> TargetResult {
    failed(target, ProbeErrorKind::ReadTimeout, Instant::now())
}
