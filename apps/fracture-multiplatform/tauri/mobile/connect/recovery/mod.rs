//! Rebuilds an explicitly authorized relay lease from Android's sealed discovery state.

#[cfg(target_os = "android")]
mod android;
#[cfg(any(target_os = "android", test))]
pub(in crate::mobile) mod tracked;

use std::future::Future;
use std::path::Path;
use std::time::Duration;

use proxy_core::config::mobile::XraySessionSpec;
use proxy_core::relay::{
    subscription_digest, BindingV1, PreparedBinding, PreparedRelay, RelayPath, SessionResource,
    TransportPolicy, VkTurnCredentials,
};
use proxy_core::{IpcErrorKind, ProxyError};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::mobile::discovery::keystore::SealedManifestEnvelope;
use crate::mobile::discovery::{canonical_url_digest, plan, LoadedDiscoveryState};
use crate::mobile::persistence::{RelayRecoveryGrant, RelaySessionIntent};
use crate::mobile::{build_android_session_spec_for, AndroidRouting};

const SEALED_VK_AUTH_REL_PATH: &str = "mobile-foundation/vk-auth.sealed.json";

#[derive(Deserialize)]
struct SealedVkAccountRecord {
    access_token: String,
}

fn load_sealed_vk_token_with<UnsealFn>(
    data_dir: &Path,
    unseal: UnsealFn,
) -> Option<Zeroizing<String>>
where
    UnsealFn: FnOnce(&SealedManifestEnvelope) -> Result<String, String>,
{
    let bytes = std::fs::read(data_dir.join(SEALED_VK_AUTH_REL_PATH)).ok()?;
    let envelope: SealedManifestEnvelope = serde_json::from_slice(&bytes).ok()?;
    if !envelope.is_valid_format() {
        return None;
    }
    let plaintext = Zeroizing::new(unseal(&envelope).ok()?);
    let record: SealedVkAccountRecord = serde_json::from_str(&plaintext).ok()?;
    (!record.access_token.trim().is_empty()).then(|| Zeroizing::new(record.access_token))
}

fn load_vk_token_if_upgrade_needed<UnsealFn>(
    binding: &BindingV1,
    now: i64,
    data_dir: &Path,
    unseal: UnsealFn,
) -> Option<Zeroizing<String>>
where
    UnsealFn: FnOnce(&SealedManifestEnvelope) -> Result<String, String>,
{
    if !relay_auth::adapter::vk_turn_needs_upgrade(binding, now) {
        return None;
    }
    load_sealed_vk_token_with(data_dir, unseal)
}

struct RecoveryPlanRequest<'a> {
    data_dir: &'a Path,
    candidate: &'a RecoveryCandidate,
    generation: i64,
    consent: RelayRecoveryGrant,
    now: i64,
    boot_ms: u64,
}

fn plan_and_register_recovery_with_unseal<Ctx, UnsealFn, IssueFn, IssueFut, AuthFn>(
    ctx: &mut Ctx,
    req: RecoveryPlanRequest<'_>,
    unseal: UnsealFn,
    issue: IssueFn,
    still_authorized: AuthFn,
) -> Option<RecoveryPlan>
where
    UnsealFn: FnOnce(&mut Ctx, &SealedManifestEnvelope) -> Result<String, String>,
    IssueFn: FnOnce(Zeroizing<String>) -> IssueFut,
    IssueFut: Future<Output = Result<(VkTurnCredentials, Box<dyn SessionResource>), ProxyError>>,
    AuthFn: FnOnce(&mut Ctx, &str) -> bool,
{
    let vk_token =
        load_vk_token_if_upgrade_needed(&req.candidate.binding, req.now, req.data_dir, |env| {
            unseal(ctx, env)
        });
    plan_and_register_recovery(
        req.candidate,
        req.generation,
        req.consent,
        req.boot_ms,
        |binding, budget_ms| {
            prepare_recovery_binding_with_token(binding, vk_token, req.now, budget_ms, issue)
        },
        |session_id| still_authorized(ctx, session_id),
    )
}

#[cfg(target_os = "android")]
async fn issue_live_vk_turn(
    token: Zeroizing<String>,
    now: i64,
) -> Result<(VkTurnCredentials, Box<dyn SessionResource>), ProxyError> {
    let client = relay_auth::VkCallsClient::new().map_err(relay_auth::map_vk_error)?;
    let (issued, active_call) = client
        .start_and_acquire_turn(token.as_str())
        .await
        .map_err(relay_auth::map_vk_error)?;
    let resource: Box<dyn SessionResource> = Box::new(relay_auth::VkCallResource::new(active_call));
    Ok((issued.to_relay_credentials(now), resource))
}

fn prepare_recovery_binding_with_token<IssueFn, IssueFut>(
    binding: &BindingV1,
    vk_token: Option<Zeroizing<String>>,
    now: i64,
    budget_ms: u64,
    issue: IssueFn,
) -> Result<PreparedBinding, ProxyError>
where
    IssueFn: FnOnce(Zeroizing<String>) -> IssueFut,
    IssueFut: Future<Output = Result<(VkTurnCredentials, Box<dyn SessionResource>), ProxyError>>,
{
    let (effective_binding, resource) = tauri::async_runtime::block_on(async {
        tokio::time::timeout(
            Duration::from_millis(budget_ms),
            relay_auth::adapter::prepare_vk_binding_with(
                binding,
                now,
                || async { Ok(vk_token) },
                issue,
            ),
        )
        .await
        .map_err(|_| {
            ProxyError::new(
                IpcErrorKind::EgressUnreachable,
                "relay.deadline_exceeded",
                "ICE signaling credential issuance timed out",
            )
        })?
    })?;
    Ok(PreparedBinding {
        binding: effective_binding,
        resource,
    })
}

fn plan_and_register_recovery<PrepFn, AuthFn>(
    candidate: &RecoveryCandidate,
    generation: i64,
    consent: RelayRecoveryGrant,
    boot_ms: u64,
    prepare_binding: PrepFn,
    still_authorized: AuthFn,
) -> Option<RecoveryPlan>
where
    PrepFn: FnOnce(&BindingV1, u64) -> Result<PreparedBinding, ProxyError>,
    AuthFn: FnOnce(&str) -> bool,
{
    let prepared =
        candidate.prepare_with(u64::try_from(generation).ok()?, boot_ms, prepare_binding)?;
    tracked::track(
        prepared.plan.session_id.clone(),
        generation,
        consent,
        prepared.resource,
    );
    // A discovery commit that finished just before tracking must also veto this plan.
    if !still_authorized(&prepared.plan.session_id) {
        tracked::release(&prepared.plan.session_id);
        return None;
    }
    Some(prepared.plan)
}

struct RecoveryCandidate {
    spec: XraySessionSpec,
    tag: String,
    binding: BindingV1,
    lease_deadline_ms: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RecoveryPlan {
    session_id: String,
    request_json: String,
    prepare_deadline_ms: u64,
    lease_deadline_ms: u64,
}

struct PreparedRecovery {
    plan: RecoveryPlan,
    resource: Option<Box<dyn SessionResource>>,
}

fn recovery_candidate(
    snapshot: &LoadedDiscoveryState,
    grant: &RelayRecoveryGrant,
    routing: &AndroidRouting,
    wall_unix_ms: u64,
    boot_ms: u64,
) -> Option<RecoveryCandidate> {
    let stored = snapshot.subscription.as_ref()?;
    let source = stored.subscription_url.as_deref()?;
    if stored.source_kind != "url"
        || canonical_url_digest(source) != grant.subscription_url_hash
        || subscription_digest(stored.content.as_bytes()) != grant.subscription_digest
    {
        return None;
    }
    let now_unix = i64::try_from(wall_unix_ms / 1_000).ok()?;
    let manifest = snapshot.usable_manifest_at(now_unix)?;
    let policy = TransportPolicy::Require {
        binding_id: grant.binding_id.clone(),
    };
    let planned = plan::plan_mobile_relay(
        stored,
        Some(&grant.profile_identity),
        Some(&grant.outbound_digest),
        Some(manifest),
        &policy,
        now_unix,
    )
    .ok()?;
    let mut binding = planned.binding_for(&grant.binding_id)?.clone();
    binding.expires_at = binding.expires_at.min(manifest.manifest.expires_at);
    if binding.expires_at != grant.expires_at_unix_secs
        || plan::binding_credentials_digest(&binding) != grant.binding_digest
    {
        return None;
    }
    let lease_deadline_ms = plan::binding_deadline_ms(
        &binding,
        snapshot.relay_clock_floor_unix(),
        wall_unix_ms,
        boot_ms,
    )?;

    let (spec, tag) = super::relay_candidate_tags(
        stored.selected_profile_tag.as_deref(),
        &stored.preview.capabilities.profiles,
    )
    .into_iter()
    .find_map(|candidate_tag| {
        let template = build_android_session_spec_for(
            &stored.content,
            stored.port,
            candidate_tag,
            routing,
            None,
        )
        .ok()?;
        let (tag, identity, digest, _) = plan::routed_outbound_fingerprint(
            &template.config_json,
            candidate_tag,
            template.active_outbound.as_deref(),
        )?;
        if identity != grant.profile_identity || digest != grant.outbound_digest {
            return None;
        }
        let spec =
            build_android_session_spec_for(&stored.content, stored.port, Some(&tag), routing, None)
                .ok()?;
        Some((spec, tag))
    })?;

    Some(RecoveryCandidate {
        spec,
        tag,
        binding,
        lease_deadline_ms,
    })
}

impl RecoveryCandidate {
    fn prepare_with<F>(
        &self,
        generation: u64,
        boot_ms: u64,
        prepare_binding: F,
    ) -> Option<PreparedRecovery>
    where
        F: FnOnce(&BindingV1, u64) -> Result<PreparedBinding, ProxyError>,
    {
        let prepare_deadline_ms = self
            .lease_deadline_ms
            .min(boot_ms.checked_add(plan::prepare_budget_ms(self.binding.provider))?);
        let budget = prepare_deadline_ms.checked_sub(boot_ms)?;
        if generation == 0 || budget == 0 {
            return None;
        }
        let prepared = prepare_binding(&self.binding, budget).ok()?;
        let request_json =
            match plan::build_prepare_request_json(generation, &prepared.binding, budget) {
                Ok(request_json) => request_json,
                Err(_) => {
                    tracked::release_resource(prepared.resource);
                    return None;
                }
            };
        Some(PreparedRecovery {
            plan: RecoveryPlan {
                session_id: self.spec.session_id.clone(),
                request_json,
                prepare_deadline_ms,
                lease_deadline_ms: self.lease_deadline_ms,
            },
            resource: prepared.resource,
        })
    }

    fn patch(
        mut self,
        grant: RelayRecoveryGrant,
        session_id: String,
        generation: i64,
        loopback_port: u16,
        lease: i64,
        attempt_id: i64,
    ) -> Option<(XraySessionSpec, RelaySessionIntent)> {
        let id = uuid::Uuid::parse_str(&session_id).ok()?;
        if session_id != id.to_string() || generation <= 0 || lease <= 0 || attempt_id <= 0 {
            return None;
        }
        let prepared = PreparedRelay {
            generation: u64::try_from(generation).ok()?,
            lease_id: lease.to_string(),
            loopback_port,
            physical_endpoints: Vec::new(),
        };
        let path = RelayPath::Relay {
            binding_id: grant.binding_id.clone(),
        };
        self.spec.session_id.clone_from(&session_id);
        let mut spec = plan::patch_session_spec_for_relay(
            self.spec,
            Some(&self.tag),
            &grant.profile_identity,
            &grant.outbound_digest,
            &path,
            Some(&prepared),
        )
        .ok()?;
        super::configure_relay_egress_budget(&mut spec, self.binding.provider);
        let intent = RelaySessionIntent {
            version: 1,
            session_id,
            relay_required: true,
            binding_id: Some(grant.binding_id.as_str().to_owned()),
            attempt_id: Some(attempt_id),
            generation: Some(generation.try_into().ok()?),
            deadline_unix_secs: Some(grant.expires_at_unix_secs),
            recovery_grant: Some(grant),
        };
        Some((spec, intent))
    }
}

#[cfg(test)]
mod tests;
