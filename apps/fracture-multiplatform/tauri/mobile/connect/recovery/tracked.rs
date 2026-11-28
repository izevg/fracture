use std::sync::Mutex;

use proxy_core::relay::subscription_digest;

use crate::mobile::discovery::{canonical_url_digest, plan, StoredRelayManifest};
use crate::mobile::persistence::RelayRecoveryGrant;
use crate::mobile::StoredMobileSubscription;

#[derive(Clone, PartialEq, Eq)]
struct ActiveRecovery {
    session_id: String,
    generation: i64,
    grant: RelayRecoveryGrant,
}

static SERVICE_RECOVERY: Mutex<Option<ActiveRecovery>> = Mutex::new(None);

pub(super) fn track(session_id: String, generation: i64, grant: RelayRecoveryGrant) {
    *SERVICE_RECOVERY.lock().unwrap_or_else(|p| p.into_inner()) = Some(ActiveRecovery {
        session_id,
        generation,
        grant,
    });
}

pub(super) fn is_tracked(session_id: &str, generation: i64, grant: &RelayRecoveryGrant) -> bool {
    SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|active| {
            active.session_id == session_id
                && active.generation == generation
                && &active.grant == grant
        })
}

pub(super) fn owns_attempt(session_id: &str, generation: i64) -> bool {
    SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|active| active.session_id == session_id && active.generation == generation)
}

pub(super) fn owns_grant(session_id: &str, grant: &RelayRecoveryGrant) -> bool {
    SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|active| active.session_id == session_id && &active.grant == grant)
}

pub(super) fn release(session_id: &str) {
    let mut current = SERVICE_RECOVERY.lock().unwrap_or_else(|p| p.into_inner());
    if current
        .as_ref()
        .is_some_and(|active| active.session_id == session_id)
    {
        *current = None;
    }
}

/// Discovery must also cancel service-owned leases after the Activity first opens.
pub(in crate::mobile) fn should_withdraw(
    subscribing: bool,
    next_sub: &StoredMobileSubscription,
    next_manifest: Option<&StoredRelayManifest>,
    now_unix: i64,
) -> bool {
    let observed = SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();
    let Some(observed) = observed else {
        return false;
    };
    if !subscribing && !grant_invalidated(&observed.grant, next_sub, next_manifest, now_unix) {
        return false;
    }
    let mut current = SERVICE_RECOVERY.lock().unwrap_or_else(|p| p.into_inner());
    if current.as_ref() != Some(&observed) {
        return false;
    }
    *current = None;
    true
}

fn grant_invalidated(
    grant: &RelayRecoveryGrant,
    next_sub: &StoredMobileSubscription,
    next_manifest: Option<&StoredRelayManifest>,
    now_unix: i64,
) -> bool {
    next_sub.source_kind != "url"
        || next_sub
            .subscription_url
            .as_deref()
            .is_none_or(|url| canonical_url_digest(url) != grant.subscription_url_hash)
        || subscription_digest(next_sub.content.as_bytes()) != grant.subscription_digest
        || plan::should_withdraw_active_binding(
            &plan::ActiveRelayBindingSnapshot {
                binding_id: grant.binding_id.clone(),
                profile_identity: grant.profile_identity.clone(),
                outbound_digest: grant.outbound_digest.clone(),
                binding_digest: grant.binding_digest.clone(),
                effective_expires_at: grant.expires_at_unix_secs,
            },
            next_sub,
            next_manifest,
            now_unix,
        )
}
