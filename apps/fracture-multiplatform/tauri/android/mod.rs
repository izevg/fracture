//! Android host plugins bridging the Rust shell to the Kotlin VPN/settings plugins.

#[cfg(any(mobile, test))]
#[cfg_attr(not(mobile), allow(dead_code))]
pub mod logger;
#[cfg(mobile)]
pub mod relay_auth;
#[cfg(mobile)]
pub mod settings_plugin;
#[cfg(target_os = "android")]
pub mod update;
#[cfg(any(mobile, test))]
#[cfg_attr(not(mobile), allow(dead_code))]
pub mod vpn_plugin;
