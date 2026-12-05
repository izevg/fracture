//! Descriptor for the ICE signaling relay provider.

use crate::consts::net::ICE_SIGNALING_LABEL;
use crate::relay::ports::{
    ProviderAuthRequirement, ProviderDescriptor, ProviderLifecycle, ProviderTimingPolicy,
};
use crate::relay::{RelayProvider, BINDING_WIRE_VERSION_V1, VK_TURN_CREDENTIALS_WIRE_VERSION};

pub const SUPPORTED_WIRES: &[u32] = &[BINDING_WIRE_VERSION_V1, VK_TURN_CREDENTIALS_WIRE_VERSION];

pub const DESCRIPTOR: ProviderDescriptor = ProviderDescriptor {
    id: "vk_turn",
    provider: RelayProvider::VkTurn,
    display_label: ICE_SIGNALING_LABEL,
    lifecycle: ProviderLifecycle::Active,
    supported_wires: SUPPORTED_WIRES,
    auth: ProviderAuthRequirement::UserOAuth { account_kind: "vk" },
    timing: ProviderTimingPolicy {
        connect_budget_secs: 35,
        prepare_budget_ms: 15_000,
        egress_probe_timeout_ms: 20_000,
        use_serial_bulk_probe: true,
    },
    priority_rank: 10,
};
