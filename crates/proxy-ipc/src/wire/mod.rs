//! Wire layer: length-prefixed framing plus the client and server halves.

pub mod client;
#[cfg(target_os = "linux")]
pub mod desktop_proxy;
pub mod protocol;
pub mod server;
