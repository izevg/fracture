//! Bypass provider registry enforcing lifecycle states (`active`, `deprecated`,
//! `disabled`) and centralizing per-provider metadata & timing policies.

use std::collections::BTreeSet;

use super::ports::{
    ProviderAuthRequirement, ProviderDescriptor, ProviderLifecycle, ProviderTimingPolicy,
};
use super::providers::builtin_descriptors;
use super::{BindingV1, RelayProvider};

/// Environment variable accepting a comma-separated list of provider IDs to
/// disable at runtime (e.g. `FRACTURE_DISABLED_PROVIDERS=telemost_sfu`).
pub const DISABLED_PROVIDERS_ENV: &str = "FRACTURE_DISABLED_PROVIDERS";

/// Registry of known bypass transport providers and operational kill-switches.
#[derive(Debug, Clone)]
pub struct ProviderRegistry {
    descriptors: Vec<ProviderDescriptor>,
    disabled_overrides: BTreeSet<RelayProvider>,
}

impl Default for ProviderRegistry {
    fn default() -> Self {
        Self::builtin()
    }
}

impl ProviderRegistry {
    /// Constructs a registry containing all built-in provider descriptors.
    #[must_use]
    pub fn builtin() -> Self {
        Self::with_descriptors(builtin_descriptors())
    }

    /// Constructs a registry from built-in descriptors and applies any
    /// kill-switch overrides listed in [`DISABLED_PROVIDERS_ENV`].
    #[must_use]
    pub fn from_env() -> Self {
        let mut reg = Self::builtin();
        if let Ok(raw) = std::env::var(DISABLED_PROVIDERS_ENV) {
            reg.apply_disabled_csv(&raw);
        }
        reg
    }

    /// Constructs a registry from custom descriptors (useful for testing or
    /// custom builds with subsets of providers).
    #[must_use]
    pub fn with_descriptors(descriptors: Vec<ProviderDescriptor>) -> Self {
        Self {
            descriptors,
            disabled_overrides: BTreeSet::new(),
        }
    }

    /// Disables any providers whose canonical wire IDs appear in a comma-separated list.
    pub fn apply_disabled_csv(&mut self, csv: &str) {
        for raw_id in csv.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            if let Some(desc) = self.descriptors.iter().find(|d| d.id == raw_id) {
                self.disabled_overrides.insert(desc.provider);
            }
        }
    }

    /// Disables `provider` operationally without removing its code or manifest schema.
    pub fn disable(&mut self, provider: RelayProvider) {
        self.disabled_overrides.insert(provider);
    }

    /// Clears a runtime kill-switch override for `provider`.
    pub fn enable(&mut self, provider: RelayProvider) {
        self.disabled_overrides.remove(&provider);
    }

    /// Looks up the descriptor for `provider`.
    #[must_use]
    pub fn descriptor(&self, provider: RelayProvider) -> Option<&ProviderDescriptor> {
        self.descriptors.iter().find(|d| d.provider == provider)
    }

    /// Effective lifecycle taking runtime kill-switch overrides into account.
    #[must_use]
    pub fn effective_lifecycle(&self, provider: RelayProvider) -> ProviderLifecycle {
        if self.disabled_overrides.contains(&provider) {
            return ProviderLifecycle::Disabled;
        }
        self.descriptor(provider)
            .map_or(ProviderLifecycle::Disabled, |d| d.lifecycle)
    }

    /// Returns true if `provider` is registered and not disabled.
    #[must_use]
    pub fn is_enabled(&self, provider: RelayProvider) -> bool {
        !matches!(
            self.effective_lifecycle(provider),
            ProviderLifecycle::Disabled
        )
    }

    /// Returns true if `provider` is enabled and accepts `wire_version`.
    #[must_use]
    pub fn supports_wire(&self, provider: RelayProvider, wire_version: u32) -> bool {
        self.is_enabled(provider)
            && self
                .descriptor(provider)
                .is_some_and(|d| d.supported_wires.contains(&wire_version))
    }

    /// Returns whether `binding` is allowed to run under current lifecycle and wire gates.
    #[must_use]
    pub fn is_binding_usable(&self, binding: &BindingV1) -> bool {
        self.supports_wire(binding.provider, binding.wire_version)
    }

    /// Filters a binding list to entries whose provider is enabled and wire is supported.
    #[must_use]
    pub fn filter_usable_bindings(&self, bindings: &[BindingV1]) -> Vec<BindingV1> {
        bindings
            .iter()
            .filter(|b| self.is_binding_usable(b))
            .cloned()
            .collect()
    }

    /// Returns the timing policy for `provider` (falling back to safe defaults if unregistered).
    #[must_use]
    pub fn timing(&self, provider: RelayProvider) -> ProviderTimingPolicy {
        self.descriptor(provider)
            .map(|d| d.timing)
            .unwrap_or(ProviderTimingPolicy {
                connect_budget_secs: 45,
                prepare_budget_ms: 30_000,
                egress_probe_timeout_ms: 20_000,
                use_serial_bulk_probe: false,
            })
    }

    /// Returns the display label for `provider`.
    #[must_use]
    pub fn display_label(&self, provider: RelayProvider) -> &'static str {
        self.descriptor(provider)
            .map_or(provider.as_str(), |d| d.display_label)
    }

    /// Returns the auth requirement for `provider`.
    #[must_use]
    pub fn auth_requirement(&self, provider: RelayProvider) -> ProviderAuthRequirement {
        self.descriptor(provider)
            .map_or(ProviderAuthRequirement::None, |d| d.auth)
    }

    /// Lists all currently enabled provider IDs in registration order.
    #[must_use]
    pub fn active_provider_ids(&self) -> Vec<&'static str> {
        self.descriptors
            .iter()
            .filter(|d| self.is_enabled(d.provider))
            .map(|d| d.id)
            .collect()
    }
}

#[cfg(test)]
mod tests;
