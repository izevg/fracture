//! Windows named pipe listener and client.

use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};
use std::time::Duration;

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::sync::Mutex;

use crate::error::IpcError;
use crate::paths;

/// Number of pre-created listening pipe instances kept ready for concurrent clients.
///
/// Windows Named Pipes have no kernel listen backlog queue like Unix sockets: if only
/// one server instance exists, concurrent `CreateFileW` calls racing the gap between
/// `connect()` completing and the next `CreateNamedPipeW` immediately fail with
/// `ERROR_PIPE_BUSY` (os error 231).
const PIPE_BACKLOG: usize = 8;

/// Maximum time a client retries `ERROR_PIPE_BUSY` before failing with [`IpcError::Timeout`].
const CONNECT_BUSY_TIMEOUT: Duration = Duration::from_secs(5);
const CONNECT_RETRY_INITIAL: Duration = Duration::from_millis(5);
const CONNECT_RETRY_MAX: Duration = Duration::from_millis(25);

#[cfg(windows)]
mod pipe_security {
    use std::mem;
    use std::ptr;

    use crate::error::IpcError;
    use windows_sys::Win32::Foundation::{LocalFree, HLOCAL};
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::{PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES};

    /// SECURITY_ATTRIBUTES for a named pipe limited to administrators and the
    /// interactive user session (per product plan).
    pub struct PipeSecurityAttributes {
        pub attributes: SECURITY_ATTRIBUTES,
        security_descriptor: PSECURITY_DESCRIPTOR,
    }

    impl PipeSecurityAttributes {
        pub fn new() -> Result<Self, IpcError> {
            // SY = LocalSystem (service), BA = built-in administrators, IU = interactive users.
            let sddl: Vec<u16> = "D:(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;IU)\0"
                .encode_utf16()
                .collect();

            let mut security_descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
            let ok = unsafe {
                ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut security_descriptor,
                    ptr::null_mut(),
                )
            };

            if ok == 0 {
                return Err(IpcError::Io(std::io::Error::last_os_error()));
            }

            Ok(Self {
                attributes: SECURITY_ATTRIBUTES {
                    nLength: mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                    lpSecurityDescriptor: security_descriptor,
                    bInheritHandle: 0,
                },
                security_descriptor,
            })
        }
    }

    impl Drop for PipeSecurityAttributes {
        fn drop(&mut self) {
            if !self.security_descriptor.is_null() {
                unsafe {
                    LocalFree(self.security_descriptor as HLOCAL);
                }
            }
        }
    }
}

#[cfg(windows)]
fn create_pipe_server(path: &str, first_instance: bool) -> Result<NamedPipeServer, IpcError> {
    let security = pipe_security::PipeSecurityAttributes::new()?;
    let server = unsafe {
        // The SECURITY_ATTRIBUTES and descriptor are valid for the duration of
        // the CreateNamedPipeW call and are released only after the handle is created.
        ServerOptions::new()
            .first_pipe_instance(first_instance)
            .create_with_security_attributes_raw(
                path,
                &security.attributes as *const _ as *mut core::ffi::c_void,
            )?
    };
    drop(security);
    Ok(server)
}

#[cfg(not(windows))]
fn create_pipe_server(path: &str, first_instance: bool) -> Result<NamedPipeServer, IpcError> {
    let _ = first_instance;
    Err(IpcError::Io(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "named pipes are only supported on Windows",
    )))
}

struct ListenerPool {
    servers: Vec<NamedPipeServer>,
    cursor: usize,
}

/// Named pipe listener for IPC connections.
pub struct PlatformListener {
    inner: Mutex<ListenerPool>,
    path: String,
}

impl PlatformListener {
    /// Creates a named pipe server pool at the given path.
    pub fn bind(path: impl Into<String>) -> Result<Self, IpcError> {
        let path = path.into();
        let mut servers = Vec::with_capacity(PIPE_BACKLOG);
        servers.push(create_pipe_server(&path, true)?);
        for _ in 1..PIPE_BACKLOG {
            servers.push(create_pipe_server(&path, false)?);
        }
        Ok(Self {
            inner: Mutex::new(ListenerPool { servers, cursor: 0 }),
            path,
        })
    }

    /// Accepts the next incoming connection across all listening instances and
    /// immediately replenishes the accepted slot.
    pub async fn accept(&self) -> Result<PlatformStream, IpcError> {
        let mut guard = self.inner.lock().await;
        let pool = &mut *guard;
        let path = self.path.as_str();
        let connected = accept_from_pool(&mut pool.servers, &mut pool.cursor, || {
            create_pipe_server(path, false)
        })
        .await?;
        Ok(PlatformStream::Server(connected))
    }

    /// Returns the bound named pipe path.
    pub fn path(&self) -> &str {
        &self.path
    }
}

trait PipeSlot {
    fn connect_fut(&self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + '_>>;
}

impl PipeSlot for NamedPipeServer {
    fn connect_fut(&self) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + '_>> {
        Box::pin(self.connect())
    }
}

async fn accept_from_pool<S, Replenish>(
    servers: &mut [S],
    cursor: &mut usize,
    mut replenish: Replenish,
) -> Result<S, IpcError>
where
    S: PipeSlot,
    Replenish: FnMut() -> Result<S, IpcError>,
{
    let len = servers.len();
    loop {
        let start = *cursor % len;
        let (idx, outcome) = {
            let mut futs: Vec<_> = servers.iter().map(PipeSlot::connect_fut).collect();
            std::future::poll_fn(|cx| {
                for offset in 0..len {
                    let idx = (start + offset) % len;
                    if let Poll::Ready(res) = futs[idx].as_mut().poll(cx) {
                        return Poll::Ready((idx, res));
                    }
                }
                Poll::Pending
            })
            .await
        };

        let next = replenish()?;
        let connected = std::mem::replace(&mut servers[idx], next);
        *cursor = (idx + 1) % len;

        match outcome {
            Ok(()) => return Ok(connected),
            Err(_) => {
                // Drop the failed slot (already replaced above) and keep serving.
                drop(connected);
            }
        }
    }
}

/// Connected named pipe stream.
pub enum PlatformStream {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

#[cfg(windows)]
fn is_pipe_busy(err: &std::io::Error) -> bool {
    err.raw_os_error() == Some(windows_sys::Win32::Foundation::ERROR_PIPE_BUSY as i32)
}

#[cfg(not(windows))]
fn is_pipe_busy(_err: &std::io::Error) -> bool {
    false
}

async fn open_with_busy_retry<T, F>(
    mut open: F,
    timeout: Duration,
    initial_backoff: Duration,
    max_backoff: Duration,
) -> Result<T, IpcError>
where
    F: FnMut() -> std::io::Result<T>,
{
    let deadline = tokio::time::Instant::now() + timeout;
    let mut backoff = initial_backoff;
    loop {
        match open() {
            Ok(client) => return Ok(client),
            Err(err) if is_pipe_busy(&err) => {
                let now = tokio::time::Instant::now();
                if now >= deadline {
                    return Err(IpcError::Timeout);
                }
                let wait = backoff.min(deadline - now);
                tokio::time::sleep(wait).await;
                backoff = (backoff * 2).min(max_backoff);
            }
            Err(err) => return Err(IpcError::Io(err)),
        }
    }
}

impl PlatformStream {
    /// Connects to a named pipe at the given path, retrying transient `ERROR_PIPE_BUSY`.
    pub async fn connect(path: impl AsRef<str>) -> Result<Self, IpcError> {
        let target = std::ffi::OsStr::new(path.as_ref());
        let client = open_with_busy_retry(
            || ClientOptions::new().open(target),
            CONNECT_BUSY_TIMEOUT,
            CONNECT_RETRY_INITIAL,
            CONNECT_RETRY_MAX,
        )
        .await?;
        Ok(Self::Client(client))
    }

    /// Raw pipe handle for `GetNamedPipeClientProcessId`.
    #[cfg(windows)]
    pub(crate) fn as_raw_handle(&self) -> Option<std::os::windows::io::RawHandle> {
        use std::os::windows::io::AsRawHandle;
        match self {
            Self::Server(stream) => Some(stream.as_raw_handle()),
            Self::Client(stream) => Some(stream.as_raw_handle()),
        }
    }
}

impl AsyncRead for PlatformStream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        match self.get_mut() {
            Self::Server(stream) => Pin::new(stream).poll_read(cx, buf),
            Self::Client(stream) => Pin::new(stream).poll_read(cx, buf),
        }
    }
}

impl AsyncWrite for PlatformStream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<Result<usize, std::io::Error>> {
        match self.get_mut() {
            Self::Server(stream) => Pin::new(stream).poll_write(cx, buf),
            Self::Client(stream) => Pin::new(stream).poll_write(cx, buf),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Result<(), std::io::Error>> {
        match self.get_mut() {
            Self::Server(stream) => Pin::new(stream).poll_flush(cx),
            Self::Client(stream) => Pin::new(stream).poll_flush(cx),
        }
    }

    fn poll_shutdown(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Result<(), std::io::Error>> {
        match self.get_mut() {
            Self::Server(stream) => Pin::new(stream).poll_shutdown(cx),
            Self::Client(stream) => Pin::new(stream).poll_shutdown(cx),
        }
    }
}

/// Binds the default IPC listener for the current platform.
pub async fn bind_ipc_listener() -> Result<PlatformListener, IpcError> {
    PlatformListener::bind(paths::ipc_endpoint())
}

#[cfg(all(windows, test))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use windows_sys::Win32::Foundation::ERROR_PIPE_BUSY;

    fn pipe_busy_error() -> std::io::Error {
        std::io::Error::from_raw_os_error(ERROR_PIPE_BUSY as i32)
    }

    #[tokio::test]
    async fn busy_retry_succeeds_once_pipe_instance_opens() {
        let mut outcomes = std::collections::VecDeque::from([
            Err(pipe_busy_error()),
            Err(pipe_busy_error()),
            Err(pipe_busy_error()),
            Ok(42usize),
        ]);
        let mut attempts = 0usize;

        let value = open_with_busy_retry(
            || {
                attempts += 1;
                outcomes.pop_front().expect("queued outcome")
            },
            Duration::from_secs(1),
            Duration::from_millis(1),
            Duration::from_millis(5),
        )
        .await
        .expect("connect should succeed after transient ERROR_PIPE_BUSY");

        assert_eq!(value, 42);
        assert_eq!(attempts, 4);
    }

    #[tokio::test(start_paused = true)]
    async fn busy_retry_times_out_when_pipe_stays_busy() {
        let mut attempts = 0usize;
        let err = open_with_busy_retry(
            || {
                attempts += 1;
                Err::<(), _>(pipe_busy_error())
            },
            Duration::from_millis(25),
            Duration::from_millis(2),
            Duration::from_millis(5),
        )
        .await
        .expect_err("persistent ERROR_PIPE_BUSY must time out");

        assert!(matches!(err, IpcError::Timeout));
        assert!(attempts >= 2);
    }

    #[tokio::test]
    async fn busy_retry_does_not_retry_non_busy_errors() {
        let mut attempts = 0usize;
        let err = open_with_busy_retry(
            || {
                attempts += 1;
                Err::<(), _>(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    "pipe missing",
                ))
            },
            Duration::from_secs(1),
            Duration::from_millis(1),
            Duration::from_millis(5),
        )
        .await
        .expect_err("NotFound must fail immediately");

        assert!(matches!(
            err,
            IpcError::Io(ref io) if io.kind() == std::io::ErrorKind::NotFound
        ));
        assert_eq!(attempts, 1);
    }

    async fn run_concurrent_echo_workload(
        pipe: String,
        listener: PlatformListener,
        clients: usize,
    ) -> Vec<(u8, u8)> {
        let server = tokio::spawn(async move {
            for _ in 0..clients {
                let mut stream = listener.accept().await.expect("accept client");
                tokio::spawn(async move {
                    let mut byte = [0u8; 1];
                    stream.read_exact(&mut byte).await.expect("read byte");
                    stream.write_all(&byte).await.expect("echo byte");
                });
            }
        });

        let mut handles = Vec::with_capacity(clients);
        for i in 0..clients {
            let endpoint = pipe.clone();
            handles.push(tokio::spawn(async move {
                let mut client = PlatformStream::connect(&endpoint)
                    .await
                    .expect("client connect must not fail with ERROR_PIPE_BUSY");
                let token = [i as u8];
                client.write_all(&token).await.expect("write token");
                let mut reply = [0u8; 1];
                client.read_exact(&mut reply).await.expect("read reply");
                (token[0], reply[0])
            }));
        }

        let mut pairs = Vec::with_capacity(clients);
        for handle in handles {
            pairs.push(handle.await.expect("client task"));
        }
        server.await.expect("server task");
        pairs
    }

    #[tokio::test]
    async fn concurrent_clients_exceeding_backlog_connect_without_pipe_busy() {
        const CLIENTS: usize = PIPE_BACKLOG * 4;
        let pipe = format!(
            r"\\.\pipe\Fracture-concurrent-backlog-{}",
            std::process::id()
        );
        let listener = PlatformListener::bind(&pipe).expect("bind pipe pool");

        let pairs = tokio::time::timeout(
            Duration::from_secs(10),
            run_concurrent_echo_workload(pipe, listener, CLIENTS),
        )
        .await
        .expect("concurrent pipe clients must complete within 10s");

        let expected: Vec<(u8, u8)> = (0..CLIENTS as u8).map(|token| (token, token)).collect();
        assert_eq!(pairs, expected);
    }

    #[tokio::test]
    async fn accept_from_pool_recycles_failed_slot_and_accepts_next_ready_slot() {
        struct FakeSlot {
            id: usize,
            connect: fn() -> std::io::Result<()>,
        }

        fn broken_pipe_err() -> std::io::Result<()> {
            Err(std::io::Error::new(
                std::io::ErrorKind::BrokenPipe,
                "client dropped",
            ))
        }

        fn ready_ok() -> std::io::Result<()> {
            Ok(())
        }

        impl PipeSlot for FakeSlot {
            fn connect_fut(
                &self,
            ) -> Pin<Box<dyn Future<Output = std::io::Result<()>> + Send + '_>> {
                let connect = self.connect;
                Box::pin(async move { connect() })
            }
        }

        let mut servers = vec![
            FakeSlot {
                id: 1,
                connect: broken_pipe_err,
            },
            FakeSlot {
                id: 2,
                connect: ready_ok,
            },
        ];
        let mut cursor = 0usize;
        let mut next_id = 10usize;
        let mut replenish = || {
            let id = next_id;
            next_id += 1;
            Ok(FakeSlot {
                id,
                connect: ready_ok,
            })
        };

        let first = accept_from_pool(&mut servers, &mut cursor, &mut replenish)
            .await
            .expect("first accept must recycle broken slot and return next healthy slot");
        let second = accept_from_pool(&mut servers, &mut cursor, &mut replenish)
            .await
            .expect("second accept must succeed from replenished slot");

        assert_eq!(first.id, 2);
        assert_eq!(second.id, 10);
    }

    async fn drop_abrupt_clients(pipe: &str, count: usize) {
        for _ in 0..count {
            let dropped = PlatformStream::connect(pipe)
                .await
                .expect("client connect before abrupt drop");
            drop(dropped);
        }
    }

    async fn echo_first_live_client(listener: PlatformListener) {
        loop {
            let mut stream = listener.accept().await.expect("listener must stay alive");
            let mut byte = [0u8; 1];
            if stream.read_exact(&mut byte).await.is_ok() {
                stream.write_all(&byte).await.expect("echo live client");
                return;
            }
        }
    }

    #[tokio::test]
    async fn listener_keeps_serving_after_abrupt_client_disconnects() {
        let pipe = format!(
            r"\\.\pipe\Fracture-abrupt-disconnect-{}",
            std::process::id()
        );
        let listener = PlatformListener::bind(&pipe).expect("bind pipe pool");

        drop_abrupt_clients(&pipe, PIPE_BACKLOG).await;
        let server = tokio::spawn(echo_first_live_client(listener));
        let endpoint = pipe.clone();
        let reply = tokio::time::timeout(Duration::from_secs(5), async move {
            let mut client = PlatformStream::connect(&endpoint)
                .await
                .expect("live client must connect after abrupt drops");
            client.write_all(&[0x5Au8]).await.expect("write probe");
            let mut reply = [0u8; 1];
            client.read_exact(&mut reply).await.expect("read probe");
            server.await.expect("server task");
            reply
        })
        .await
        .expect("live client roundtrip after abrupt drops must finish");

        assert_eq!(reply, [0x5Au8]);
    }
}
