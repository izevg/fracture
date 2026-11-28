//! macOS-specific desktop integration: daemon registration, legacy cleanup, wake observer.

#[cfg(target_os = "macos")]
pub mod legacy;
pub mod service;
#[cfg(target_os = "macos")]
pub mod wake;
