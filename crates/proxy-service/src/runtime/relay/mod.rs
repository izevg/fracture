//! Desktop proxy-mode control pipe for the bundled Fracture relay process.

pub(crate) mod planning;
pub(crate) mod probe;

#[cfg(test)]
mod tests;

use std::net::{Ipv4Addr, SocketAddrV4};
use std::num::NonZeroU16;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use proxy_core::relay::manifest::{BindingV1, ProviderParameters, RelayProvider};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::time::{timeout, timeout_at, Instant};

const CONTROL_VERSION: u32 = 1;
const MAX_FRAME_BYTES: usize = 1 << 20;
const STOP_TIMEOUT: Duration = Duration::from_secs(2);

/// Actor connection attempt and physical network snapshot identifiers.
#[derive(Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct SessionKey {
    pub generation: i64,
    pub network_epoch: i64,
}

/// Bounded errors safe to emit in diagnostic output.
#[derive(Debug, Error)]
pub enum SidecarError {
    #[error("relay binding expired")]
    Expired,
    #[error("relay control deadline exceeded")]
    Deadline,
    #[error("relay process could not start ({0:?})")]
    Launch(std::io::ErrorKind),
    #[error("relay process closed its control pipe")]
    Closed,
    #[error("relay control pipe I/O failed ({0:?})")]
    Io(std::io::ErrorKind),
    #[error("invalid relay control frame")]
    Protocol,
    #[error("relay sidecar does not support the binding provider or wire version")]
    UnsupportedBinding,
    #[error("relay adapter failed ({0:?})")]
    Provider(FailureKind),
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureKind {
    InvalidRequest,
    UnsupportedProvider,
    UnsupportedWireVersion,
    DnsFailed,
    BootstrapUnavailable,
    TransportFailed,
    PeerIncompatible,
    EndpointBlocked,
    Canceled,
    DeadlineExceeded,
    InternalError,
    #[serde(other)]
    Unknown,
}

/// A single prepared lease and the private process that owns it.
///
/// Routing and egress verification remain the caller's responsibility. Dropping
/// the lease kills its child even when preparation or shutdown is cancelled.
pub struct ActiveRelay {
    child: Child,
    pipe: Pipe<BufReader<ChildStdout>, ChildStdin>,
    session: SessionKey,
    ready: Ready,
    expiration: Instant,
}

impl ActiveRelay {
    /// Starts the trusted bundled executable and prepares one proxy-mode lease.
    pub async fn prepare(
        executable: &Path,
        binding: &BindingV1,
        session: SessionKey,
        deadline: Instant,
    ) -> Result<Self, SidecarError> {
        if !executable.is_absolute() || session.generation <= 0 || session.network_epoch < 0 {
            return Err(SidecarError::Protocol);
        }
        let remaining = binding
            .expires_at
            .saturating_mul(1000)
            .saturating_sub(chrono::Utc::now().timestamp_millis());
        if remaining <= 0 {
            return Err(SidecarError::Expired);
        }
        let expiration = Instant::now()
            .checked_add(Duration::from_millis(remaining as u64))
            .ok_or(SidecarError::Protocol)?;
        let deadline = deadline.min(expiration);
        if deadline <= Instant::now() {
            return Err(SidecarError::Deadline);
        }
        timeout_at(deadline, async {
            let mut child = Command::new(executable)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .kill_on_drop(true)
                .spawn()
                .map_err(|error| SidecarError::Launch(error.kind()))?;
            let input = child.stdin.take().ok_or(SidecarError::Closed)?;
            let output = child.stdout.take().ok_or(SidecarError::Closed)?;
            let mut pipe = Pipe::new(BufReader::new(output), input);
            pipe.negotiate(binding.provider, binding.wire_version)
                .await?;
            let deadline_ms = i64::try_from(
                deadline
                    .saturating_duration_since(Instant::now())
                    .as_millis(),
            )
            .map_err(|_| SidecarError::Protocol)?;
            if deadline_ms == 0 {
                return Err(SidecarError::Deadline);
            }
            pipe.write(&PipeCommand::Prepare {
                request: PrepareRequest {
                    version: CONTROL_VERSION,
                    generation: session.generation,
                    network_epoch: session.network_epoch,
                    binding_id: binding.binding_id.as_str(),
                    provider: binding.provider,
                    wire_version: binding.wire_version,
                    parameters: &binding.parameters,
                    deadline_ms,
                },
            })
            .await?;
            let ready = pipe.read_ready(session).await?;
            if Instant::now() >= deadline {
                return Err(SidecarError::Deadline);
            }
            Ok(Self {
                child,
                pipe,
                session,
                ready,
                expiration,
            })
        })
        .await
        .map_err(|_| SidecarError::Deadline)?
    }

    #[must_use]
    pub fn loopback_addr(&self) -> SocketAddrV4 {
        SocketAddrV4::new(Ipv4Addr::LOCALHOST, self.ready.port.get())
    }

    #[must_use]
    pub fn lease_id(&self) -> i64 {
        self.ready.lease
    }

    /// Resolves when the active lease is lost, expires, or violates the protocol.
    /// Can be cancelled and resumed while the actor handles another event.
    pub async fn wait_for_loss(&mut self) -> SidecarError {
        match timeout_at(self.expiration, self.pipe.read::<Event>()).await {
            Ok(Ok(event))
                if event.matches(self.session)
                    && event.lease == self.ready.lease
                    && matches!(
                        (event.kind, event.phase),
                        (EventKind::Lost, Some(Phase::Lost))
                            | (EventKind::Failed, Some(Phase::Failed))
                    ) =>
            {
                event.failure()
            }
            Ok(Ok(_)) => SidecarError::Protocol,
            Ok(Err(error)) => error,
            Err(_) => SidecarError::Expired,
        }
    }

    /// Stops the lease and reaps its process, with kill-on-drop on timeout.
    pub async fn stop(mut self) -> Result<(), SidecarError> {
        timeout(STOP_TIMEOUT, async {
            self.pipe
                .write(&PipeCommand::Stop {
                    lease: self.ready.lease,
                })
                .await?;
            self.pipe
                .read_stopped(self.session, self.ready.lease)
                .await?;
            self.pipe
                .input
                .shutdown()
                .await
                .map_err(|error| SidecarError::Io(error.kind()))?;
            drop(self.pipe.input);
            let status = self
                .child
                .wait()
                .await
                .map_err(|error| SidecarError::Io(error.kind()))?;
            if status.success() {
                Ok(())
            } else {
                Err(SidecarError::Closed)
            }
        })
        .await
        .map_err(|_| SidecarError::Deadline)?
    }
}

#[derive(Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum PipeCommand<'a> {
    Hello,
    Prepare { request: PrepareRequest<'a> },
    Stop { lease: i64 },
}

#[derive(Serialize)]
struct PrepareRequest<'a> {
    version: u32,
    generation: i64,
    network_epoch: i64,
    binding_id: &'a str,
    provider: RelayProvider,
    wire_version: u32,
    parameters: &'a ProviderParameters,
    deadline_ms: i64,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum EventKind {
    Hello,
    Accepted,
    Preparing,
    Ready,
    Failed,
    Lost,
    Stopped,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Phase {
    Preparing,
    Ready,
    Failed,
    Lost,
    Stopped,
}

#[derive(Deserialize)]
struct Hello {
    version: u32,
    kind: EventKind,
    providers: Vec<String>,
    wires: Vec<u32>,
}

#[derive(Deserialize)]
struct Event {
    version: u32,
    #[serde(flatten)]
    session: SessionKey,
    kind: EventKind,
    phase: Option<Phase>,
    #[serde(default)]
    lease: i64,
    loopback_port: Option<NonZeroU16>,
    error_kind: Option<FailureKind>,
}

impl Event {
    fn matches(&self, session: SessionKey) -> bool {
        self.version == CONTROL_VERSION && self.session == session
    }

    fn failure(self) -> SidecarError {
        SidecarError::Provider(self.error_kind.unwrap_or(FailureKind::Unknown))
    }
}

#[derive(Debug)]
struct Ready {
    lease: i64,
    port: NonZeroU16,
}

struct Pipe<R, W> {
    output: R,
    input: W,
    frame: Vec<u8>,
}

impl<R: AsyncBufRead + Unpin, W: AsyncWrite + Unpin> Pipe<R, W> {
    fn new(output: R, input: W) -> Self {
        Self {
            output,
            input,
            frame: Vec::new(),
        }
    }

    async fn write(&mut self, cmd: &PipeCommand<'_>) -> Result<(), SidecarError> {
        let mut frame = serde_json::to_vec(cmd).map_err(|_| SidecarError::Protocol)?;
        // The Go scanner counts the delimiter toward the stdin frame limit.
        if frame.len() >= MAX_FRAME_BYTES {
            return Err(SidecarError::Protocol);
        }
        frame.push(b'\n');
        self.input
            .write_all(&frame)
            .await
            .map_err(|error| SidecarError::Io(error.kind()))
    }

    async fn read<T: DeserializeOwned>(&mut self) -> Result<T, SidecarError> {
        loop {
            let chunk = self
                .output
                .fill_buf()
                .await
                .map_err(|error| SidecarError::Io(error.kind()))?;
            if chunk.is_empty() {
                return if self.frame.is_empty() {
                    Err(SidecarError::Closed)
                } else {
                    Err(SidecarError::Protocol)
                };
            }
            let newline = chunk.iter().position(|&value| value == b'\n');
            let data_len = newline.unwrap_or(chunk.len());
            if self.frame.len().saturating_add(data_len) > MAX_FRAME_BYTES {
                return Err(SidecarError::Protocol);
            }
            self.frame.extend_from_slice(&chunk[..data_len]);
            self.output
                .consume(data_len + usize::from(newline.is_some()));
            if newline.is_some() {
                let parsed =
                    serde_json::from_slice(&self.frame).map_err(|_| SidecarError::Protocol);
                self.frame.clear();
                return parsed;
            }
        }
    }

    async fn negotiate(
        &mut self,
        provider: RelayProvider,
        wire_version: u32,
    ) -> Result<(), SidecarError> {
        self.write(&PipeCommand::Hello).await?;
        let response: Hello = self.read().await?;
        if response.version != CONTROL_VERSION || !matches!(response.kind, EventKind::Hello) {
            return Err(SidecarError::Protocol);
        }
        if !response.wires.contains(&wire_version)
            || !response
                .providers
                .iter()
                .any(|value| value == provider.as_str())
        {
            return Err(SidecarError::UnsupportedBinding);
        }
        Ok(())
    }

    async fn read_ready(&mut self, session: SessionKey) -> Result<Ready, SidecarError> {
        let accepted: Event = self.read().await?;
        if !accepted.matches(session) {
            return Err(SidecarError::Protocol);
        }
        if matches!(accepted.kind, EventKind::Failed)
            && matches!(accepted.phase, Some(Phase::Failed))
            && accepted.lease == 0
        {
            return Err(accepted.failure());
        }
        let lease = accepted.lease;
        if !matches!(accepted.kind, EventKind::Accepted) || lease <= 0 {
            return Err(SidecarError::Protocol);
        }
        let mut preparing = false;
        loop {
            let event: Event = self.read().await?;
            if !event.matches(session) || event.lease != lease {
                return Err(SidecarError::Protocol);
            }
            match (&event.kind, &event.phase) {
                (EventKind::Preparing, Some(Phase::Preparing)) if !preparing => preparing = true,
                (EventKind::Ready, Some(Phase::Ready)) => {
                    let port = event.loopback_port.ok_or(SidecarError::Protocol)?;
                    return Ok(Ready { lease, port });
                }
                (EventKind::Failed, Some(Phase::Failed)) | (EventKind::Lost, Some(Phase::Lost)) => {
                    return Err(event.failure());
                }
                _ => return Err(SidecarError::Protocol),
            }
        }
    }

    async fn read_stopped(&mut self, session: SessionKey, lease: i64) -> Result<(), SidecarError> {
        let event: Event = self.read().await?;
        if !event.matches(session) || event.lease != lease {
            return Err(SidecarError::Protocol);
        }
        match (&event.kind, &event.phase) {
            (EventKind::Stopped, Some(Phase::Stopped)) => Ok(()),
            (EventKind::Failed, Some(Phase::Failed)) | (EventKind::Lost, Some(Phase::Lost)) => {
                Err(event.failure())
            }
            _ => Err(SidecarError::Protocol),
        }
    }
}
