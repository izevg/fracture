use std::sync::Mutex;

use proxy_core::relay::{subscription_digest, SessionResource};

use crate::mobile::discovery::{canonical_url_digest, plan, StoredRelayManifest};
use crate::mobile::persistence::RelayRecoveryGrant;
use crate::mobile::StoredMobileSubscription;

#[derive(Clone, PartialEq, Eq)]
struct ActiveRecoveryKey {
    session_id: String,
    generation: i64,
    grant: RelayRecoveryGrant,
}

struct ActiveRecovery {
    key: ActiveRecoveryKey,
    resource: Option<Box<dyn SessionResource>>,
}

static SERVICE_RECOVERY: Mutex<Option<ActiveRecovery>> = Mutex::new(None);

pub(super) fn release_resource(resource: Option<Box<dyn SessionResource>>) {
    let Some(resource) = resource else {
        return;
    };
    let future = resource.release();
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(future);
    } else {
        tauri::async_runtime::spawn(future);
    }
}

pub(super) fn track(
    session_id: String,
    generation: i64,
    grant: RelayRecoveryGrant,
    resource: Option<Box<dyn SessionResource>>,
) {
    let replaced = {
        let mut current = SERVICE_RECOVERY.lock().unwrap_or_else(|p| p.into_inner());
        current.replace(ActiveRecovery {
            key: ActiveRecoveryKey {
                session_id,
                generation,
                grant,
            },
            resource,
        })
    };
    release_resource(replaced.and_then(|active| active.resource));
}

pub(super) fn is_tracked(session_id: &str, generation: i64, grant: &RelayRecoveryGrant) -> bool {
    SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|active| {
            active.key.session_id == session_id
                && active.key.generation == generation
                && &active.key.grant == grant
        })
}

pub(super) fn owns_attempt(session_id: &str, generation: i64) -> bool {
    SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|active| {
            active.key.session_id == session_id && active.key.generation == generation
        })
}

pub(super) fn owns_grant(session_id: &str, grant: &RelayRecoveryGrant) -> bool {
    SERVICE_RECOVERY
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .as_ref()
        .is_some_and(|active| active.key.session_id == session_id && &active.key.grant == grant)
}

pub(super) fn release(session_id: &str) {
    let removed = {
        let mut current = SERVICE_RECOVERY.lock().unwrap_or_else(|p| p.into_inner());
        if current
            .as_ref()
            .is_some_and(|active| active.key.session_id == session_id)
        {
            current.take()
        } else {
            None
        }
    };
    release_resource(removed.and_then(|active| active.resource));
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
        .as_ref()
        .map(|active| active.key.clone());
    let Some(observed) = observed else {
        return false;
    };
    if !subscribing && !grant_invalidated(&observed.grant, next_sub, next_manifest, now_unix) {
        return false;
    }
    let removed = {
        let mut current = SERVICE_RECOVERY.lock().unwrap_or_else(|p| p.into_inner());
        if current.as_ref().map(|active| &active.key) != Some(&observed) {
            return false;
        }
        current.take()
    };
    release_resource(removed.and_then(|active| active.resource));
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
