//! Platform transports (unix socket / Windows named pipe) and peer authentication.

pub mod peer;

#[cfg(unix)]
pub mod unix;

#[cfg(windows)]
pub mod windows;

#[cfg(not(any(unix, windows)))]
pub mod unix;

#[cfg(unix)]
pub use unix::{bind_ipc_listener, PlatformListener, PlatformStream};

#[cfg(windows)]
pub use windows::{bind_ipc_listener, PlatformListener, PlatformStream};

#[cfg(all(not(unix), not(windows)))]
pub use unix::{bind_ipc_listener, PlatformListener, PlatformStream};
