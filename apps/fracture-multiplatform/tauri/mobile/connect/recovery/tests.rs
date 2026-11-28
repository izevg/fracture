use super::*;
use crate::mobile::discovery::keystore::{
    RelaySecretBox, SealedManifestEnvelope, SEALED_FORMAT_V1,
};
use crate::mobile::discovery::{
    commit_discovery_transaction_at, load_discovery_state_at,
    plan::binding_credentials_digest,
    plan::tests::{load_fixture, make_stored_sub},
    DiscoveryTransaction,
};
use proxy_core::relay::{subscription_digest, Digest256};
use proxy_core::xray::connect::ProfileIdentity;
use std::fs;
use std::path::PathBuf;

struct TestStorage(PathBuf);

impl TestStorage {
    fn new() -> Self {
        let dir =
            std::env::temp_dir().join(format!("fracture-relay-recovery-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }
}

impl Drop for TestStorage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct TestSecretBox;

impl RelaySecretBox for TestSecretBox {
    fn seal(&self, plaintext_json: &str) -> Result<SealedManifestEnvelope, String> {
        Ok(SealedManifestEnvelope {
            format: SEALED_FORMAT_V1.to_string(),
            iv_b64: "test-iv".to_string(),
            ciphertext_b64: plaintext_json.to_string(),
        })
    }

    fn unseal(&self, envelope: &SealedManifestEnvelope) -> Result<String, String> {
        Ok(envelope.ciphertext_b64.clone())
    }
}

fn recovery_fixture() -> (TestStorage, LoadedDiscoveryState, RelayRecoveryGrant, i64) {
    let (body, manifest, now) = load_fixture();
    let stored = make_stored_sub(body);
    let profile = &manifest.manifest.profiles[0];
    let binding = &profile.transports[0];
    let grant = RelayRecoveryGrant {
        subscription_url_hash: crate::mobile::discovery::canonical_url_digest(&manifest.source_url),
        subscription_digest: subscription_digest(stored.content.as_bytes()),
        profile_identity: serde_json::from_value::<ProfileIdentity>(serde_json::json!(
            profile.profile_identity
        ))
        .unwrap(),
        outbound_digest: profile.outbound_digest.clone(),
        binding_id: binding.binding_id.clone(),
        binding_digest: binding_credentials_digest(binding),
        expires_at_unix_secs: binding.expires_at.min(manifest.manifest.expires_at),
    };
    let storage = TestStorage::new();
    let bundle = storage.0.join("relay-manifest.json");
    let watermark = storage.0.join("relay-watermark.json");
    commit_discovery_transaction_at(
        &bundle,
        &watermark,
        None,
        &TestSecretBox,
        DiscoveryTransaction::SaveSubscription {
            subscription: &stored,
            manifest: Some(&manifest),
        },
        now,
    )
    .unwrap();
    let loaded = load_discovery_state_at(&bundle, &watermark, None, &TestSecretBox).unwrap();
    (storage, loaded, grant, now)
}

#[test]
fn committed_binding_stages_a_fresh_lease_without_pruning_the_current_session() {
    let (storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let current = recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500)
        .expect("the exact committed grant must recover");
    let direct_spec = current.spec.clone();
    let previous = crate::mobile::persistence::write_session_spec_file(
        &storage.0.join("session"),
        &direct_spec,
    )
    .unwrap();

    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let prepare = candidate.prepare(42, 500).unwrap();
    let request: serde_json::Value = serde_json::from_str(&prepare.request_json).unwrap();
    let (spec, intent) = candidate
        .patch(grant.clone(), prepare.session_id, 42, 32145, 9, 21)
        .unwrap();
    let staged =
        crate::mobile::persistence::stage_recovery_session_spec(&storage.0, &spec, &intent)
            .unwrap();

    assert_ne!(staged, previous);
    assert!(previous.is_file());
    assert_eq!(request["binding_id"], grant.binding_id.as_str());
    assert_eq!(request["generation"], 42);
    assert!(prepare.lease_deadline_ms > prepare.prepare_deadline_ms);
    assert!(prepare.prepare_deadline_ms > 500);
    for config in [&spec.config_json, &spec.preflight_config_json] {
        let parsed: serde_json::Value = serde_json::from_str(config).unwrap();
        let (_, outbound) =
            plan::resolve_routed_outbound(config, spec.active_outbound.as_deref(), None)
                .expect("relay route stays pinned");
        assert!(parsed.get("routing").is_some());
        assert_eq!(outbound["settings"]["vnext"][0]["address"], "127.0.0.1");
        assert_eq!(outbound["settings"]["vnext"][0]["port"], 32145);
    }
    let intent_path = staged.with_file_name(format!("{}.intent.json", spec.session_id));
    let written: RelaySessionIntent =
        serde_json::from_slice(&fs::read(intent_path).unwrap()).unwrap();
    assert_eq!(written.recovery_grant, Some(grant));
    assert_eq!(written.attempt_id, Some(21));
    assert_eq!(written.generation, Some(42));
    assert!(
        crate::mobile::persistence::stage_recovery_session_spec(&storage.0, &spec, &intent)
            .is_err()
    );
}

#[test]
fn clock_rollback_expired_authority_and_rotated_binding_are_refused() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let routing = AndroidRouting::default();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let expiry = u64::try_from(grant.expires_at_unix_secs).unwrap() * 1_000;
    let mut rotated = grant.clone();
    rotated.binding_digest = Digest256::parse("0".repeat(64)).unwrap();

    let rollback = recovery_candidate(&snapshot, &grant, &routing, wall - 1, 500);
    let expired = recovery_candidate(&snapshot, &grant, &routing, expiry, 500);
    let wrong_binding = recovery_candidate(&snapshot, &rotated, &routing, wall, 500);

    assert!(rollback.is_none());
    assert!(expired.is_none());
    assert!(wrong_binding.is_none());
}

#[test]
fn discovery_can_withdraw_the_service_lease_and_stale_release_cannot_clear_the_owner() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let subscription = snapshot.subscription.as_ref().unwrap();
    let manifest = snapshot.manifest.as_ref().unwrap();

    tracked::track("session-new".to_owned(), 42, grant.clone());
    tracked::release("session-old");
    let retained = tracked::is_tracked("session-new", 42, &grant);
    let wrong_generation = tracked::owns_attempt("session-new", 43);
    let unchanged = tracked::should_withdraw(false, subscription, Some(manifest), now);
    let withdrawn = tracked::should_withdraw(false, subscription, None, now);
    let revoked_owner = tracked::owns_grant("session-new", &grant);
    let revoked_attempt = tracked::owns_attempt("session-new", 42);
    tracked::release("session-new");
    let cleared = tracked::should_withdraw(false, subscription, None, now);

    assert!(retained);
    assert!(!wrong_generation);
    assert!(!unchanged);
    assert!(withdrawn);
    assert!(!revoked_owner);
    assert!(!revoked_attempt);
    assert!(!cleared);
}
