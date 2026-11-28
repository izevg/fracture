//! Windows named pipe listener and client.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::windows::named_pipe::{
    ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
};
use tokio::sync::Mutex;

use crate::error::IpcError;
use crate::paths;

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
            // BA = built-in administrators, IU = interactive users.
            let sddl: Vec<u16> = "D:(A;;GA;;;BA)(A;;GA;;;IU)\0".encode_utf16().collect();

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

/// Named pipe listener for IPC connections.
pub struct PlatformListener {
    inner: Mutex<NamedPipeServer>,
    path: String,
}

impl PlatformListener {
    /// Creates a named pipe server at the given path.
    pub fn bind(path: impl Into<String>) -> Result<Self, IpcError> {
        let path = path.into();
        let inner = create_pipe_server(&path, true)?;
        Ok(Self {
            inner: Mutex::new(inner),
            path,
        })
    }

    /// Accepts the next incoming connection by waiting for a client and
    /// creating the next server instance for subsequent clients.
    pub async fn accept(&self) -> Result<PlatformStream, IpcError> {
        let mut inner = self.inner.lock().await;
        inner.connect().await?;

        let next = create_pipe_server(&self.path, false)?;
        let connected = std::mem::replace(&mut *inner, next);
        Ok(PlatformStream::Server(connected))
    }

    /// Returns the bound named pipe path.
    pub fn path(&self) -> &str {
        &self.path
    }
}

/// Connected named pipe stream.
pub enum PlatformStream {
    Server(NamedPipeServer),
    Client(NamedPipeClient),
}

impl PlatformStream {
    /// Connects to a named pipe at the given path.
    pub async fn connect(path: impl AsRef<str>) -> Result<Self, IpcError> {
        let client = ClientOptions::new().open(std::ffi::OsStr::new(path.as_ref()))?;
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
