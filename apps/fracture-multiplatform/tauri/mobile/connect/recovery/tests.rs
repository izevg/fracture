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
use proxy_core::relay::{
    subscription_digest, BoxFuture, Digest256, ProviderParameters, SessionResource,
    VkTurnCredentials, VkTurnParameters, VK_TURN_CREDENTIALS_WIRE_VERSION,
};
use proxy_core::xray::connect::ProfileIdentity;
use proxy_core::IpcErrorKind;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

static TRACKED_TEST_LOCK: Mutex<()> = Mutex::new(());

struct SignalResource {
    releases: Arc<AtomicUsize>,
    done: mpsc::SyncSender<()>,
}

impl SignalResource {
    fn pair() -> (
        Box<dyn SessionResource>,
        Arc<AtomicUsize>,
        mpsc::Receiver<()>,
    ) {
        let releases = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::sync_channel(1);
        let resource = Box::new(Self {
            releases: Arc::clone(&releases),
            done: tx,
        });
        (resource, releases, rx)
    }
}

impl SessionResource for SignalResource {
    fn kind(&self) -> &'static str {
        "test_signal_resource"
    }

    fn release(self: Box<Self>) -> BoxFuture<'static, ()> {
        let releases = self.releases;
        let done = self.done;
        Box::pin(async move {
            releases.fetch_add(1, Ordering::SeqCst);
            let _ = done.send(());
        })
    }
}

fn pass_through_binding(
    binding: &BindingV1,
    _budget_ms: u64,
) -> Result<PreparedBinding, ProxyError> {
    Ok(PreparedBinding {
        binding: binding.clone(),
        resource: None,
    })
}

fn upgraded_vk_binding(binding: &BindingV1, expires_at: i64) -> BindingV1 {
    let ProviderParameters::VkTurn(ref params) = binding.parameters else {
        panic!("recovery fixture must supply VkTurn parameters");
    };
    let mut upgraded = binding.clone();
    upgraded.wire_version = VK_TURN_CREDENTIALS_WIRE_VERSION;
    upgraded.parameters = ProviderParameters::VkTurn(Box::new(VkTurnParameters {
        turnable_client: params.turnable_client.clone(),
        turn_credentials: Some(VkTurnCredentials {
            address: "198.51.100.42:3478".to_owned(),
            extra_addresses: Vec::new(),
            username: "vk-recovery-user".to_owned(),
            password: "vk-recovery-pass".to_owned(),
            expires_at,
        }),
    }));
    upgraded
}

fn write_sealed_vk_token(data_dir: &Path, access_token: &str) {
    let sealed_path = data_dir.join(SEALED_VK_AUTH_REL_PATH);
    fs::create_dir_all(sealed_path.parent().expect("sealed auth parent dir")).unwrap();
    let plaintext = serde_json::json!({ "access_token": access_token }).to_string();
    let envelope = TestSecretBox.seal(&plaintext).unwrap();
    fs::write(sealed_path, serde_json::to_string(&envelope).unwrap()).unwrap();
}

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
    let prepared = candidate
        .prepare_with(42, 500, pass_through_binding)
        .unwrap();
    let prepare = prepared.plan;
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
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let subscription = snapshot.subscription.as_ref().unwrap();
    let manifest = snapshot.manifest.as_ref().unwrap();

    tracked::track("session-new".to_owned(), 42, grant.clone(), None);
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

#[test]
fn vk_turn_recovery_plan_embeds_upgraded_wire_v2_credentials() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let expected_expiry = now + 900;
    let upgraded = upgraded_vk_binding(&candidate.binding, expected_expiry);

    let prepared = candidate
        .prepare_with(42, 500, |_, _| {
            Ok(PreparedBinding {
                binding: upgraded,
                resource: None,
            })
        })
        .expect("upgraded VK TURN recovery plan should succeed");
    let request: serde_json::Value = serde_json::from_str(&prepared.plan.request_json).unwrap();

    assert_eq!(request["wire_version"], VK_TURN_CREDENTIALS_WIRE_VERSION);
    assert_eq!(
        request["parameters"]["turn_credentials"]["address"],
        "198.51.100.42:3478"
    );
    assert_eq!(
        request["parameters"]["turn_credentials"]["username"],
        "vk-recovery-user"
    );
    assert_eq!(
        request["parameters"]["turn_credentials"]["password"],
        "vk-recovery-pass"
    );
    assert_eq!(
        request["parameters"]["turn_credentials"]["expires_at"],
        expected_expiry
    );
}

#[test]
fn vk_turn_recovery_plan_fails_closed_when_preparer_returns_unauthorized() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();

    let prepared = candidate.prepare_with(42, 500, |_, _| {
        Err(ProxyError::with_kind(
            IpcErrorKind::Unauthorized,
            "vk_auth.not_connected",
            "Sign in to the signaling channel first",
        ))
    });

    assert!(prepared.is_none());
}

#[test]
fn absent_sealed_vk_account_fails_recovery_closed_before_launch() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();

    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant,
        500,
        |binding, budget_ms| {
            prepare_recovery_binding_at(&storage.0, &TestSecretBox, binding, budget_ms)
        },
        |_| true,
    );

    assert!(plan.is_none());
}

#[test]
fn blank_sealed_vk_token_fails_recovery_closed_before_launch() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (storage, snapshot, grant, now) = recovery_fixture();
    write_sealed_vk_token(&storage.0, "   \t\n ");
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();

    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant,
        500,
        |binding, budget_ms| {
            prepare_recovery_binding_at(&storage.0, &TestSecretBox, binding, budget_ms)
        },
        |_| true,
    );

    assert!(plan.is_none());
}

#[test]
fn fresh_wire_v2_vk_binding_bypasses_sealed_auth_and_emits_credentials() {
    let (storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let fresh_expiry = chrono::Utc::now().timestamp() + 900;
    let fresh_binding = upgraded_vk_binding(&candidate.binding, fresh_expiry);

    let prepared = prepare_recovery_binding_at(&storage.0, &TestSecretBox, &fresh_binding, 15_000)
        .expect("fresh wire-2 credentials should bypass sealed VK auth");

    assert_eq!(prepared.binding, fresh_binding);
    assert!(prepared.resource.is_none());
}

#[test]
fn post_registration_veto_clears_tracking_and_releases_resource_once() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let upgraded = upgraded_vk_binding(&candidate.binding, now + 900);
    let (resource, releases, done_rx) = SignalResource::pair();

    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant.clone(),
        500,
        |_, _| {
            Ok(PreparedBinding {
                binding: upgraded,
                resource: Some(resource),
            })
        },
        |_| false,
    );
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("vetoed plan must release its session resource");

    assert!(plan.is_none());
    assert!(!tracked::owns_grant(&candidate.spec.session_id, &grant));
    assert_eq!(releases.load(Ordering::SeqCst), 1);
}

#[test]
fn tracked_release_releases_session_resource_once() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_storage, _snapshot, grant, _now) = recovery_fixture();
    let (resource, releases, done_rx) = SignalResource::pair();

    tracked::track("session-release".to_owned(), 42, grant, Some(resource));
    tracked::release("session-release");
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("tracked resource release should complete");

    assert_eq!(releases.load(Ordering::SeqCst), 1);
}

#[test]
fn replacing_tracked_recovery_releases_previous_session_resource() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_storage, _snapshot, grant, _now) = recovery_fixture();
    let (resource, releases, done_rx) = SignalResource::pair();

    tracked::track("session-first".to_owned(), 1, grant.clone(), Some(resource));
    tracked::track("session-second".to_owned(), 2, grant, None);
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("replaced resource release should complete");
    tracked::release("session-second");

    assert_eq!(releases.load(Ordering::SeqCst), 1);
}

#[test]
fn withdrawing_tracked_recovery_releases_session_resource() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let subscription = snapshot.subscription.as_ref().unwrap();
    let (resource, releases, done_rx) = SignalResource::pair();

    tracked::track("session-withdraw".to_owned(), 7, grant, Some(resource));
    let withdrawn = tracked::should_withdraw(false, subscription, None, now);
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("withdrawn resource release should complete");

    assert!(withdrawn);
    assert_eq!(releases.load(Ordering::SeqCst), 1);
}
