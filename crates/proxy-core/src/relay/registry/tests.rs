use super::*;
use crate::relay::{BINDING_WIRE_VERSION_V1, VK_TURN_CREDENTIALS_WIRE_VERSION};

#[test]
fn builtin_registry_exposes_active_providers_and_timing() {
    let reg = ProviderRegistry::builtin();
    assert_eq!(reg.active_provider_ids(), vec!["vk_turn", "telemost_sfu"]);
    assert!(reg.is_enabled(RelayProvider::VkTurn));
    assert!(reg.is_enabled(RelayProvider::TelemostSfu));
    assert!(reg.supports_wire(RelayProvider::VkTurn, BINDING_WIRE_VERSION_V1));
    assert!(reg.supports_wire(RelayProvider::VkTurn, VK_TURN_CREDENTIALS_WIRE_VERSION));
    assert!(reg.supports_wire(RelayProvider::TelemostSfu, BINDING_WIRE_VERSION_V1));
    assert!(!reg.supports_wire(RelayProvider::TelemostSfu, VK_TURN_CREDENTIALS_WIRE_VERSION));

    assert_eq!(reg.timing(RelayProvider::VkTurn).connect_budget_secs, 35);
    assert!(reg.timing(RelayProvider::VkTurn).use_serial_bulk_probe);
    assert_eq!(
        reg.timing(RelayProvider::TelemostSfu).connect_budget_secs,
        65
    );
    assert!(!reg.timing(RelayProvider::TelemostSfu).use_serial_bulk_probe);
}

#[test]
fn runtime_kill_switch_disables_retired_provider_cleanly() {
    let mut reg = ProviderRegistry::builtin();
    reg.apply_disabled_csv("telemost_sfu, nonexistent_provider");

    assert!(reg.is_enabled(RelayProvider::VkTurn));
    assert!(!reg.is_enabled(RelayProvider::TelemostSfu));
    assert_eq!(
        reg.effective_lifecycle(RelayProvider::TelemostSfu),
        ProviderLifecycle::Disabled
    );
    assert!(!reg.supports_wire(RelayProvider::TelemostSfu, BINDING_WIRE_VERSION_V1));
    assert_eq!(reg.active_provider_ids(), vec!["vk_turn"]);

    reg.enable(RelayProvider::TelemostSfu);
    assert!(reg.is_enabled(RelayProvider::TelemostSfu));
}

#[test]
fn deprecated_provider_remains_usable_while_disabled_does_not() {
    let mut vk = crate::relay::providers::ice_signaling::DESCRIPTOR;
    vk.lifecycle = ProviderLifecycle::Deprecated;
    let mut tm = crate::relay::providers::webrtc_signaling::DESCRIPTOR;
    tm.lifecycle = ProviderLifecycle::Disabled;

    let reg = ProviderRegistry::with_descriptors(vec![vk, tm]);
    assert!(reg.is_enabled(RelayProvider::VkTurn));
    assert_eq!(
        reg.effective_lifecycle(RelayProvider::VkTurn),
        ProviderLifecycle::Deprecated
    );
    assert!(!reg.is_enabled(RelayProvider::TelemostSfu));
    assert_eq!(reg.active_provider_ids(), vec!["vk_turn"]);
}
