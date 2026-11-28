//! Shared IPC transport between Fracture tray and service.
//!
//! Framing: 4-byte big-endian length prefix + UTF-8 JSON body (max 1 MiB).
//! Request bodies deserialize to [`proxy_core::IpcCommand`]; response bodies
//! deserialize to [`proxy_core::IpcResponse`] (multiple responses per command).

#![deny(clippy::all)]

mod error;
pub mod paths;
mod transport;
mod wire;

pub use error::IpcError;
pub use transport::peer::{
    identify_peer, ConsoleUserResolver, FixedConsoleUserResolver, PeerIdentity,
    SystemConsoleUserResolver,
};
pub use transport::{PlatformListener, PlatformStream};
pub use wire::client::IpcClient;
#[cfg(target_os = "linux")]
pub use wire::desktop_proxy;
pub use wire::protocol::{decode_frame, encode_frame, read_frame, write_frame, MAX_FRAME_SIZE};
pub use wire::server::{
    accept_connections_streaming, accept_connections_with_resolver, bind_ipc_listener,
    handle_connection, handle_connection_streaming, ProgressSink,
};
