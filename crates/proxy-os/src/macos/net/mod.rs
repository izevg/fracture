//! macOS `networksetup`, `scutil` and route command wrappers.

pub mod networksetup;
pub(super) mod preferences;
pub mod route;
#[allow(dead_code)]
pub mod scutil;
