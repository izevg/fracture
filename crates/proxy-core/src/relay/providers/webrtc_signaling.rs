//! Descriptor for the WebRTC signaling relay provider.

use crate::consts::net::WEBRTC_SIGNALING_LABEL;
use crate::relay::ports::{
    ProviderAuthRequirement, ProviderDescriptor, ProviderLifecycle, ProviderTimingPolicy,
};
use crate::relay::{RelayProvider, BINDING_WIRE_VERSION_V1};

pub const SUPPORTED_WIRES: &[u32] = &[BINDING_WIRE_VERSION_V1];

pub const DESCRIPTOR: ProviderDescriptor = ProviderDescriptor {
    id: "telemost_sfu",
    provider: RelayProvider::TelemostSfu,
    display_label: WEBRTC_SIGNALING_LABEL,
    lifecycle: ProviderLifecycle::Active,
    supported_wires: SUPPORTED_WIRES,
    auth: ProviderAuthRequirement::None,
    timing: ProviderTimingPolicy {
        connect_budget_secs: 65,
        prepare_budget_ms: 30_000,
        egress_probe_timeout_ms: 25_000,
        use_serial_bulk_probe: false,
    },
    priority_rank: 20,
};
