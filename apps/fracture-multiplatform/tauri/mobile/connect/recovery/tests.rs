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

fn sample_turn_credentials(expires_at: i64) -> VkTurnCredentials {
    VkTurnCredentials {
        address: "198.51.100.42:3478".to_owned(),
        extra_addresses: Vec::new(),
        username: "vk-recovery-user".to_owned(),
        password: "vk-recovery-pass".to_owned(),
        expires_at,
    }
}

fn upgraded_vk_binding(binding: &BindingV1, expires_at: i64) -> BindingV1 {
    let ProviderParameters::VkTurn(ref params) = binding.parameters else {
        panic!("recovery fixture must supply VkTurn parameters");
    };
    let mut upgraded = binding.clone();
    upgraded.wire_version = VK_TURN_CREDENTIALS_WIRE_VERSION;
    upgraded.parameters = ProviderParameters::VkTurn(Box::new(VkTurnParameters {
        turnable_client: params.turnable_client.clone(),
        turn_credentials: Some(sample_turn_credentials(expires_at)),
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

struct CountingSecretBox {
    unseal_calls: Arc<AtomicUsize>,
}

impl CountingSecretBox {
    fn pair() -> (Self, Arc<AtomicUsize>) {
        let unseal_calls = Arc::new(AtomicUsize::new(0));
        (
            Self {
                unseal_calls: Arc::clone(&unseal_calls),
            },
            unseal_calls,
        )
    }
}

impl RelaySecretBox for CountingSecretBox {
    fn seal(&self, plaintext_json: &str) -> Result<SealedManifestEnvelope, String> {
        TestSecretBox.seal(plaintext_json)
    }

    fn unseal(&self, envelope: &SealedManifestEnvelope) -> Result<String, String> {
        self.unseal_calls.fetch_add(1, Ordering::SeqCst);
        TestSecretBox.unseal(envelope)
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
fn recovery_prepare_embeds_grant_binding_id_and_generation() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();

    let prepare = candidate
        .prepare_with(42, 500, pass_through_binding)
        .unwrap()
        .plan;
    let request: serde_json::Value = serde_json::from_str(&prepare.request_json).unwrap();

    assert_eq!(request["binding_id"], grant.binding_id.as_str());
    assert_eq!(request["generation"], 42);
}

#[test]
fn recovery_prepare_orders_boot_prepare_and_lease_deadlines() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();

    let prepare = candidate
        .prepare_with(42, 500, pass_through_binding)
        .unwrap()
        .plan;

    assert!(prepare.prepare_deadline_ms > 500);
    assert!(prepare.lease_deadline_ms > prepare.prepare_deadline_ms);
}

#[test]
fn committed_binding_stages_fresh_spec_and_intent_without_pruning_previous() {
    let (storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let current = recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500)
        .expect("the exact committed grant must recover");
    let previous = crate::mobile::persistence::write_session_spec_file(
        &storage.0.join("session"),
        &current.spec,
    )
    .unwrap();
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let prepare = candidate
        .prepare_with(42, 500, pass_through_binding)
        .unwrap()
        .plan;

    let (spec, intent) = candidate
        .patch(grant.clone(), prepare.session_id, 42, 32145, 9, 21)
        .unwrap();
    let staged =
        crate::mobile::persistence::stage_recovery_session_spec(&storage.0, &spec, &intent)
            .unwrap();
    let intent_path = staged.with_file_name(format!("{}.intent.json", spec.session_id));
    let written: RelaySessionIntent =
        serde_json::from_slice(&fs::read(intent_path).unwrap()).unwrap();

    assert_ne!(staged, previous);
    assert!(previous.is_file());
    assert_eq!(written.recovery_grant, Some(grant));
    assert_eq!(written.attempt_id, Some(21));
    assert_eq!(written.generation, Some(42));
}

#[test]
fn patched_recovery_spec_pins_session_and_preflight_configs_to_loopback_relay() {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let prepare = candidate
        .prepare_with(42, 500, pass_through_binding)
        .unwrap()
        .plan;

    let (spec, _intent) = candidate
        .patch(grant, prepare.session_id, 42, 32145, 9, 21)
        .unwrap();
    let session_cfg: serde_json::Value = serde_json::from_str(&spec.config_json).unwrap();
    let preflight_cfg: serde_json::Value =
        serde_json::from_str(&spec.preflight_config_json).unwrap();
    let (_, session_outbound) =
        plan::resolve_routed_outbound(&spec.config_json, spec.active_outbound.as_deref(), None)
            .expect("session relay route stays pinned");
    let (_, preflight_outbound) = plan::resolve_routed_outbound(
        &spec.preflight_config_json,
        spec.active_outbound.as_deref(),
        None,
    )
    .expect("preflight relay route stays pinned");

    assert!(session_cfg.get("routing").is_some());
    assert_eq!(
        session_outbound["settings"]["vnext"][0]["address"],
        "127.0.0.1"
    );
    assert_eq!(session_outbound["settings"]["vnext"][0]["port"], 32145);
    assert!(preflight_cfg.get("routing").is_some());
    assert_eq!(
        preflight_outbound["settings"]["vnext"][0]["address"],
        "127.0.0.1"
    );
    assert_eq!(preflight_outbound["settings"]["vnext"][0]["port"], 32145);
}

#[test]
fn staging_same_recovery_session_twice_is_rejected() {
    let (storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let prepare = candidate
        .prepare_with(42, 500, pass_through_binding)
        .unwrap()
        .plan;
    let (spec, intent) = candidate
        .patch(grant, prepare.session_id, 42, 32145, 9, 21)
        .unwrap();
    crate::mobile::persistence::stage_recovery_session_spec(&storage.0, &spec, &intent).unwrap();

    let duplicate =
        crate::mobile::persistence::stage_recovery_session_spec(&storage.0, &spec, &intent);

    assert!(duplicate.is_err());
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
fn nonblank_sealed_vk_token_is_consumed_and_emits_wire_v2_credentials() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (storage, snapshot, grant, now) = recovery_fixture();
    write_sealed_vk_token(&storage.0, "vk1.a.sealed-recovery-token");
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let expected_expiry = now + 900;
    let (resource, _releases, _done_rx) = SignalResource::pair();
    let observed_token = Arc::new(Mutex::new(None));
    let observed_token_write = Arc::clone(&observed_token);

    let vk_token =
        load_vk_token_if_upgrade_needed(&candidate.binding, now, &storage.0, &TestSecretBox);
    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant,
        500,
        |binding, budget_ms| {
            prepare_recovery_binding_with_token(
                binding,
                vk_token,
                now,
                budget_ms,
                move |token| async move {
                    *observed_token_write
                        .lock()
                        .unwrap_or_else(|p| p.into_inner()) = Some(token.as_str().to_owned());
                    Ok((sample_turn_credentials(expected_expiry), resource))
                },
            )
        },
        |_| true,
    )
    .expect("sealed VK token should upgrade recovery plan to wire 2");
    let request: serde_json::Value = serde_json::from_str(&plan.request_json).unwrap();
    tracked::release(&plan.session_id);
    let consumed_token = observed_token
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .clone();

    assert_eq!(
        consumed_token.as_deref(),
        Some("vk1.a.sealed-recovery-token")
    );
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
fn authenticated_recovery_retains_session_resource_until_tracked_release() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (storage, snapshot, grant, now) = recovery_fixture();
    write_sealed_vk_token(&storage.0, "vk1.a.sealed-recovery-token");
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let (resource, releases, done_rx) = SignalResource::pair();

    let vk_token =
        load_vk_token_if_upgrade_needed(&candidate.binding, now, &storage.0, &TestSecretBox);
    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant,
        500,
        |binding, budget_ms| {
            prepare_recovery_binding_with_token(
                binding,
                vk_token,
                now,
                budget_ms,
                move |_| async move { Ok((sample_turn_credentials(now + 900), resource)) },
            )
        },
        |_| true,
    )
    .expect("authenticated recovery plan should succeed");
    let releases_while_active = releases.load(Ordering::SeqCst);
    tracked::release(&plan.session_id);
    done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("resource must release when tracked session ends");
    let releases_after_end = releases.load(Ordering::SeqCst);

    assert_eq!(releases_while_active, 0);
    assert_eq!(releases_after_end, 1);
}

#[test]
fn absent_sealed_vk_account_fails_recovery_closed_before_issuer() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let issuer_calls = Arc::new(AtomicUsize::new(0));
    let issuer_counter = Arc::clone(&issuer_calls);

    let vk_token =
        load_vk_token_if_upgrade_needed(&candidate.binding, now, &storage.0, &TestSecretBox);
    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant,
        500,
        |binding, budget_ms| {
            prepare_recovery_binding_with_token(
                binding,
                vk_token,
                now,
                budget_ms,
                move |_| async move {
                    issuer_counter.fetch_add(1, Ordering::SeqCst);
                    Err(ProxyError::with_kind(
                        IpcErrorKind::Internal,
                        "test.unexpected_issue",
                        "unexpected",
                    ))
                },
            )
        },
        |_| true,
    );

    assert!(plan.is_none());
    assert_eq!(issuer_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn blank_sealed_vk_token_fails_recovery_closed_before_issuer() {
    let _guard = TRACKED_TEST_LOCK.lock().unwrap_or_else(|p| p.into_inner());
    let (storage, snapshot, grant, now) = recovery_fixture();
    write_sealed_vk_token(&storage.0, "   \t\n ");
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let issuer_calls = Arc::new(AtomicUsize::new(0));
    let issuer_counter = Arc::clone(&issuer_calls);

    let vk_token =
        load_vk_token_if_upgrade_needed(&candidate.binding, now, &storage.0, &TestSecretBox);
    let plan = plan_and_register_recovery(
        &candidate,
        42,
        grant,
        500,
        |binding, budget_ms| {
            prepare_recovery_binding_with_token(
                binding,
                vk_token,
                now,
                budget_ms,
                move |_| async move {
                    issuer_counter.fetch_add(1, Ordering::SeqCst);
                    Err(ProxyError::with_kind(
                        IpcErrorKind::Internal,
                        "test.unexpected_issue",
                        "unexpected",
                    ))
                },
            )
        },
        |_| true,
    );

    assert!(plan.is_none());
    assert_eq!(issuer_calls.load(Ordering::SeqCst), 0);
}

#[test]
fn fresh_wire_v2_vk_binding_bypasses_sealed_unseal_even_when_envelope_exists() {
    let (storage, snapshot, grant, now) = recovery_fixture();
    write_sealed_vk_token(&storage.0, "vk1.a.should-not-be-unsealed");
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let fresh_binding = upgraded_vk_binding(
        &candidate.binding,
        now + relay_auth::adapter::REFRESH_MARGIN_SECS + 1,
    );
    let (secrets, unseal_calls) = CountingSecretBox::pair();
    let issuer_calls = Arc::new(AtomicUsize::new(0));
    let issuer_counter = Arc::clone(&issuer_calls);

    let vk_token = load_vk_token_if_upgrade_needed(&fresh_binding, now, &storage.0, &secrets);
    let prepared = prepare_recovery_binding_with_token(
        &fresh_binding,
        vk_token,
        now,
        15_000,
        move |_| async move {
            issuer_counter.fetch_add(1, Ordering::SeqCst);
            Err(ProxyError::with_kind(
                IpcErrorKind::Internal,
                "test.unexpected_issue",
                "unexpected",
            ))
        },
    )
    .expect("fresh wire-2 credentials should bypass sealed auth");

    assert_eq!(prepared.binding, fresh_binding);
    assert!(prepared.resource.is_none());
    assert_eq!(unseal_calls.load(Ordering::SeqCst), 0);
    assert_eq!(issuer_calls.load(Ordering::SeqCst), 0);
}

async fn run_shared_mobile_upgrade_without_valid_token(token: Option<&str>) -> (ProxyError, usize) {
    let (_storage, snapshot, grant, now) = recovery_fixture();
    let wall = u64::try_from(now).unwrap() * 1_000;
    let candidate =
        recovery_candidate(&snapshot, &grant, &AndroidRouting::default(), wall, 500).unwrap();
    let issuer_calls = Arc::new(AtomicUsize::new(0));
    let issuer_counter = Arc::clone(&issuer_calls);
    let owned_token = token.map(|value| Zeroizing::new(value.to_owned()));

    let err = relay_auth::adapter::prepare_vk_binding_with(
        &candidate.binding,
        now,
        move || async move { Ok(owned_token) },
        move |_| async move {
            issuer_counter.fetch_add(1, Ordering::SeqCst);
            Ok::<(VkTurnCredentials, ()), ProxyError>((sample_turn_credentials(now + 900), ()))
        },
    )
    .await
    .expect_err("missing or blank mobile account token must fail fast");

    (err, issuer_calls.load(Ordering::SeqCst))
}

#[tokio::test]
async fn shared_mobile_upgrade_decision_fails_fast_for_absent_account() {
    let (err, issuer_calls) = run_shared_mobile_upgrade_without_valid_token(None).await;

    assert_eq!(err.kind, IpcErrorKind::Unauthorized);
    assert_eq!(err.code, "vk_auth.not_connected");
    assert_eq!(issuer_calls, 0);
}

#[tokio::test]
async fn shared_mobile_upgrade_decision_fails_fast_for_blank_account_token() {
    let (err, issuer_calls) = run_shared_mobile_upgrade_without_valid_token(Some("   \t\n ")).await;

    assert_eq!(err.kind, IpcErrorKind::Unauthorized);
    assert_eq!(err.code, "vk_auth.not_connected");
    assert_eq!(issuer_calls, 0);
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
    let still_owned = tracked::owns_grant(&candidate.spec.session_id, &grant);

    assert!(plan.is_none());
    assert!(!still_owned);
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
