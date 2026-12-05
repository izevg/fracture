//! Built-in bypass provider descriptors.
//!
//! Adding a new bypass transport requires adding a descriptor module here and
//! registering it in [`builtin_descriptors`].

pub mod ice_signaling;
pub mod webrtc_signaling;

use super::ports::ProviderDescriptor;

/// Returns all built-in bypass provider descriptors in deterministic registration order.
#[must_use]
pub fn builtin_descriptors() -> Vec<ProviderDescriptor> {
    vec![ice_signaling::DESCRIPTOR, webrtc_signaling::DESCRIPTOR]
}
