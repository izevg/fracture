use proxy_core::protocol::vless::PROXY_SELECTOR;
use proxy_core::relay::plan::match_profile_bindings_by_digest;
use proxy_core::relay::{
    apply_path, outbound_digest, BindingV1, ManifestV1, PreparedRelay, RelayPath,
};
use proxy_core::xray::config::build_xray_config_with_server_auto;
use proxy_core::xray::connect::{profile_identity, ProfileIdentity};
use proxy_core::{build_xray_config, TransportTuningConfig};
use serde_json::Value;

use crate::state::InnerState;
use crate::strategy::XrayRuntime;
use crate::subscription::apply::{config_ready_for_apply, xray_build_input};
use crate::subscription::discovery::{committed_manifest, CommittedBody};

pub(crate) struct RelayCandidate {
    pub(crate) tag: String,
    pub(crate) binding: BindingV1,
    pub(crate) revision: u64,
    identity: ProfileIdentity,
}

pub(crate) fn candidates(state: &InnerState, now: i64) -> Vec<RelayCandidate> {
    let Some((manifest, verified)) = committed_manifest(state, now) else {
        return Vec::new();
    };
    let Some(cache) = state.subscription_cache.as_ref() else {
        return Vec::new();
    };
    let selected = state.config.selected_profile_tag.as_deref();
    let runtime = XrayRuntime::default();
    let input = xray_build_input(
        &TransportTuningConfig::default(),
        state.config.local_port,
        cache.links.clone(),
        &state.config.whitelist,
        &state.config.bypass,
        selected,
        &runtime,
    );
    let Ok(built) = build_xray_config_with_server_auto(&input, cache.server_auto.as_ref()) else {
        return Vec::new();
    };
    let pinned = selected.filter(|tag| built.server_auto_profile_tag() != Some(*tag));
    bindings(&built.config, pinned, &manifest, verified, now)
}

pub(super) fn bindings(
    config: &Value,
    selected: Option<&str>,
    manifest: &ManifestV1,
    verified: &CommittedBody,
    now: i64,
) -> Vec<RelayCandidate> {
    let Some(outbounds) = config.get("outbounds").and_then(Value::as_array) else {
        return Vec::new();
    };
    let automatic = selected.is_none_or(|selected| {
        config
            .pointer("/routing/balancers")
            .and_then(Value::as_array)
            .is_some_and(|balancers| balancers.iter().any(|b| b["tag"] == selected))
    });
    let mut planned = Vec::new();
    for outbound in outbounds {
        let Some(tag) = outbound.get("tag").and_then(Value::as_str) else {
            continue;
        };
        if !tag.starts_with(PROXY_SELECTOR) || (!automatic && selected != Some(tag)) {
            continue;
        }
        let (Some(identity), Ok(digest)) = (profile_identity(outbound), outbound_digest(outbound))
        else {
            continue;
        };
        let mut profiles = verified.profiles.iter().filter(|profile| {
            profile.profile_identity == identity && profile.outbound_digest == digest
        });
        if !profiles
            .next()
            .is_some_and(|profile| profile.relay_eligibility.is_eligible())
            || profiles.any(|profile| !profile.relay_eligibility.is_eligible())
        {
            continue;
        }
        if let Ok(Some(profile)) =
            match_profile_bindings_by_digest(manifest, &verified.digest, &identity, &digest, now)
        {
            planned.extend(
                profile
                    .transports
                    .into_iter()
                    .map(|binding| RelayCandidate {
                        tag: tag.to_owned(),
                        binding,
                        revision: manifest.revision,
                        identity: identity.clone(),
                    }),
            );
        }
    }
    planned
}

impl RelayCandidate {
    /// Produces the configuration used for both egress verification and routed traffic.
    pub(crate) fn build_config(
        &self,
        state: &InnerState,
        prepared: &PreparedRelay,
    ) -> Option<Vec<u8>> {
        let cache = state.subscription_cache.as_ref()?;
        let runtime = XrayRuntime::default();
        let input = xray_build_input(
            &state.config.transport_tuning,
            state.config.local_port,
            cache.links.clone(),
            &state.config.whitelist,
            &state.config.bypass,
            Some(&self.tag),
            &runtime,
        );
        let mut config = build_xray_config(&input).ok()?.config;
        let outbounds = config.get_mut("outbounds")?.as_array_mut()?;
        let outbound = outbounds
            .iter_mut()
            .find(|outbound| outbound["tag"] == self.tag)?;
        *outbound = apply_path(
            outbound,
            &self.identity,
            &RelayPath::Relay {
                binding_id: self.binding.binding_id.clone(),
            },
            Some(prepared),
        )
        .ok()?;
        // Only the chosen proxy can carry routed traffic.
        outbounds.retain(|outbound| {
            outbound
                .get("tag")
                .and_then(Value::as_str)
                .is_some_and(|tag| tag == self.tag || tag == "direct" || tag == "block")
        });
        // The outbound is pinned. Periodic parallel TLS probes would compete with
        // the serialized egress check and user traffic on the shared media link.
        config.as_object_mut()?.remove("burstObservatory");
        let config = config_ready_for_apply(config, &state.xray_error_log_path);
        serde_json::to_vec(&config).ok()
    }

    /// Returns the unpatched `proxy-*` outbound and identity so path comparison
    /// can build an ephemeral probe core without affecting the live session.
    pub(crate) fn direct_outbound_for_probe(
        &self,
        state: &InnerState,
    ) -> Option<(Value, ProfileIdentity)> {
        let cache = state.subscription_cache.as_ref()?;
        let runtime = XrayRuntime::default();
        let input = xray_build_input(
            &state.config.transport_tuning,
            state.config.local_port,
            cache.links.clone(),
            &state.config.whitelist,
            &state.config.bypass,
            Some(&self.tag),
            &runtime,
        );
        let config = build_xray_config(&input).ok()?.config;
        let outbound = config
            .get("outbounds")?
            .as_array()?
            .iter()
            .find(|outbound| outbound["tag"] == self.tag)?
            .clone();
        Some((outbound, self.identity.clone()))
    }
}
