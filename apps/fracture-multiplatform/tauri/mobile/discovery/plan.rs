//! Relay path selection, Go `Prepare` request construction, and Xray session patching
//! backed solely by `proxy_core::relay`.

use std::fmt;

use proxy_core::config::mobile::{RelayEgressTarget, XraySessionSpec};
use proxy_core::protocol::subscription_body::relay_profile_fingerprints;
use proxy_core::protocol::vless::PROXY_SELECTOR;
use proxy_core::relay::{
    apply_path, match_profile_bindings, outbound_digest, plan_relay_paths, subscription_digest,
    BindingV1, Digest256, MatchedProfile, PreparedRelay, ProfileFingerprint, ProviderParameters,
    PublisherId, RelayError, RelayPath, RelayProvider, TransportPolicy,
};
use proxy_core::xray::connect::{profile_identity, ProfileIdentity};
use serde::Serialize;
use serde_json::Value;

use super::StoredRelayManifest;
use crate::mobile::StoredMobileSubscription;

const CONTROL_CONTRACT_VERSION: u32 = 1;
pub fn prepare_budget_ms(provider: RelayProvider) -> u64 {
    proxy_core::relay::ProviderRegistry::from_env()
        .timing(provider)
        .prepare_budget_ms
}

#[cfg(target_os = "android")]
pub fn boottime_ms() -> u64 {
    use rustix::time::{clock_gettime, ClockId};
    let time = clock_gettime(ClockId::Boottime);
    u64::try_from(time.tv_sec).unwrap_or(0) * 1_000
        + u64::try_from(time.tv_nsec).unwrap_or(0) / 1_000_000
}

#[cfg(not(target_os = "android"))]
pub fn boottime_ms() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Redacted request payload sent over Tauri/Kotlin to Go `adapters/relay/mobile.Prepare`.
#[derive(Clone, PartialEq, Eq, Serialize)]
pub struct RelayPrepareRequest {
    pub version: u32,
    pub generation: u64,
    pub network_epoch: i64,
    pub binding_id: PublisherId,
    pub provider: RelayProvider,
    pub wire_version: u32,
    pub parameters: ProviderParameters,
    pub deadline_ms: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resolver_addrs: Vec<String>,
}

impl fmt::Debug for RelayPrepareRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelayPrepareRequest")
            .field("version", &self.version)
            .field("generation", &self.generation)
            .field("network_epoch", &self.network_epoch)
            .field("binding_id", &self.binding_id)
            .field("provider", &self.provider)
            .field("wire_version", &self.wire_version)
            .field("parameters", &"[REDACTED]")
            .field("deadline_ms", &self.deadline_ms)
            .field("resolver_addrs", &self.resolver_addrs)
            .finish()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RelayPlanError {
    #[error(transparent)]
    Relay(#[from] RelayError),
    #[error("No VLESS profile available for relay planning")]
    MissingProfile,
    #[error("Session config patch error: {0}")]
    Patch(String),
}

#[derive(Debug, Clone)]
pub struct PlannedMobileRelay {
    pub fingerprint: ProfileFingerprint,
    pub matched: Option<MatchedProfile>,
    pub paths: Vec<RelayPath>,
}

impl PlannedMobileRelay {
    /// Returns the matching [`BindingV1`] for a planned [`RelayPath::Relay`].
    #[must_use]
    pub fn binding_for(&self, binding_id: &PublisherId) -> Option<&BindingV1> {
        self.matched
            .as_ref()
            .and_then(|m| m.transports.iter().find(|b| &b.binding_id == binding_id))
    }
}

/// Selects the routed profile and preserves eligibility from the raw subscription.
fn select_subscription_fingerprint(
    stored: &StoredMobileSubscription,
    expected_identity: Option<&ProfileIdentity>,
    expected_outbound_digest: Option<&Digest256>,
) -> Option<ProfileFingerprint> {
    let profiles = relay_profile_fingerprints(&stored.content);
    let mut selected = profiles.first()?;
    if let Some(identity) = expected_identity {
        if let Some(profile) = profiles.iter().find(|profile| {
            &profile.profile_identity == identity
                && expected_outbound_digest.is_none_or(|digest| &profile.outbound_digest == digest)
        }) {
            selected = profile;
        } else if expected_outbound_digest.is_some() {
            return None;
        }
    }
    // Normalization can make distinct raw panel entries look like one outbound. Match the
    // desktop rule and decline relay if any raw copy of the selected outbound is ineligible.
    let ineligible = profiles.iter().find(|profile| {
        !profile.relay_eligibility.is_eligible()
            && profile.profile_identity == selected.profile_identity
            && profile.outbound_digest == selected.outbound_digest
    });
    Some(ineligible.unwrap_or(selected).clone())
}

fn tag_of(outbound: &Value) -> Option<&str> {
    outbound.get("tag").and_then(Value::as_str)
}

fn config_routes_via_balancer(config: &Value) -> bool {
    config
        .pointer("/routing/rules")
        .and_then(Value::as_array)
        .is_some_and(|rules| {
            rules.iter().any(|rule| {
                rule.get("balancerTag")
                    .and_then(Value::as_str)
                    .is_some_and(|tag| !tag.is_empty())
            })
        })
}

/// Resolves the actual routed proxy `(tag, outbound_json)` inside `config_json`.
/// Rejects ambiguous unpinned balancer routes (`selected_profile_tag == None` with `balancerTag`)
/// so relay never patches one member while proxy traffic can still balance onto Direct outbounds.
#[must_use]
pub fn resolve_routed_outbound(
    config_json: &str,
    selected_profile_tag: Option<&str>,
    active_outbound: Option<&str>,
) -> Option<(String, Value)> {
    let config: Value = serde_json::from_str(config_json).ok()?;
    let outbounds = config.get("outbounds")?.as_array()?;

    let find_tag = |wanted: &str| {
        outbounds
            .iter()
            .find(|o| tag_of(o) == Some(wanted))
            .map(|o| (wanted.to_string(), o.clone()))
    };

    if let Some(selected) = selected_profile_tag.filter(|t| !t.is_empty()) {
        if let Some(found) = find_tag(selected) {
            return Some(found);
        }
    }
    if config_routes_via_balancer(&config) {
        return None;
    }
    if let Some(rules) = config.pointer("/routing/rules").and_then(Value::as_array) {
        for rule in rules {
            if let Some(rule_tag) = rule.get("outboundTag").and_then(Value::as_str) {
                if rule_tag.starts_with(PROXY_SELECTOR) {
                    if let Some(found) = find_tag(rule_tag) {
                        return Some(found);
                    }
                }
            }
        }
    }
    if let Some(active) = active_outbound.filter(|t| !t.is_empty()) {
        if let Some(found) = find_tag(active) {
            return Some(found);
        }
    }
    let proxy_count = outbounds
        .iter()
        .filter(|o| tag_of(o).is_some_and(|tag| tag.starts_with(PROXY_SELECTOR)))
        .count();
    if proxy_count > 1 {
        return None;
    }
    outbounds
        .iter()
        .find(|o| tag_of(o).is_some_and(|tag| tag.starts_with(PROXY_SELECTOR)))
        .and_then(|o| tag_of(o).map(|tag| (tag.to_string(), o.clone())))
}

/// Extracts `(ProfileIdentity, Digest256)` for the actual routed proxy outbound in `config_json`.
#[must_use]
pub fn routed_outbound_fingerprint(
    config_json: &str,
    selected_profile_tag: Option<&str>,
    active_outbound: Option<&str>,
) -> Option<(String, ProfileIdentity, Digest256, Value)> {
    let (tag, outbound) =
        resolve_routed_outbound(config_json, selected_profile_tag, active_outbound)?;
    let identity = profile_identity(&outbound)?;
    let digest = outbound_digest(&outbound).ok()?;
    Some((tag, identity, digest, outbound))
}

/// Computes identity, eligibility, manifest match, and ordered candidate paths via `proxy_core::relay`.
pub fn plan_mobile_relay(
    stored: &StoredMobileSubscription,
    expected_identity: Option<&ProfileIdentity>,
    expected_outbound_digest: Option<&Digest256>,
    manifest: Option<&StoredRelayManifest>,
    policy: &TransportPolicy,
    now_unix: i64,
) -> Result<PlannedMobileRelay, RelayPlanError> {
    let fingerprint =
        select_subscription_fingerprint(stored, expected_identity, expected_outbound_digest)
            .ok_or(RelayPlanError::MissingProfile)?;

    let matched = match manifest {
        Some(envelope) if envelope.is_valid_at(now_unix) => {
            match match_profile_bindings(
                &envelope.manifest,
                stored.content.as_bytes(),
                &fingerprint.profile_identity,
                &fingerprint.outbound_digest,
                now_unix,
            ) {
                Ok(found) => found,
                Err(error) => {
                    if matches!(policy, TransportPolicy::Require { .. }) {
                        return Err(RelayPlanError::Relay(error));
                    }
                    log::warn!("[fracture] ignoring unusable relay manifest in auto mode: {error}");
                    None
                }
            }
        }
        _ => None,
    };

    let paths = plan_relay_paths(policy, matched.as_ref(), &fingerprint.relay_eligibility)?;
    Ok(PlannedMobileRelay {
        fingerprint,
        matched,
        paths,
    })
}

/// Builds a frozen contract v1 `Prepare` JSON request for the given binding.
pub fn build_prepare_request_json(
    generation: u64,
    binding: &BindingV1,
    deadline_ms: u64,
) -> Result<String, RelayPlanError> {
    let payload = RelayPrepareRequest {
        version: CONTROL_CONTRACT_VERSION,
        generation: generation.max(1),
        network_epoch: 0,
        binding_id: binding.binding_id.clone(),
        provider: binding.provider,
        wire_version: binding.wire_version,
        parameters: binding.parameters.clone(),
        deadline_ms,
        resolver_addrs: Vec::new(),
    };
    serde_json::to_string(&payload).map_err(|e| RelayPlanError::Patch(e.to_string()))
}

/// Anchors the already-clamped binding expiration to the Android boot clock.
/// A wall clock behind the last verified time cannot anchor a fresh lease.
#[must_use]
pub fn binding_deadline_ms(
    binding: &BindingV1,
    watermark_unix: i64,
    wall_unix_ms: u64,
    boot_ms: u64,
) -> Option<u64> {
    let expires = u64::try_from(binding.expires_at).ok()?.checked_mul(1_000)?;
    let floor = u64::try_from(watermark_unix.max(0))
        .ok()?
        .checked_mul(1_000)?;
    if wall_unix_ms < floor {
        return None;
    }
    let remaining = expires.checked_sub(wall_unix_ms)?;
    (remaining != 0)
        .then(|| boot_ms.checked_add(remaining))
        .flatten()
}

/// Returns `true` ONLY when an authoritative new discovery snapshot withdraws the active relay
/// binding (either downgrading to `DirectOnly` or removing `active_binding_id`).
#[must_use]
pub fn should_withdraw_active_relay(
    active_binding_id: &PublisherId,
    next_manifest: Option<&StoredRelayManifest>,
) -> bool {
    let Some(envelope) = next_manifest else {
        return true;
    };
    !envelope.manifest.profiles.iter().any(|profile| {
        profile
            .transports
            .iter()
            .any(|b| &b.binding_id == active_binding_id)
    })
}

/// Canonical digest over a binding's provider, wire version, and secret parameters so updates
/// rotating credentials or provider targets cannot reuse an old lease even with the same `binding_id`.
#[must_use]
pub fn binding_credentials_digest(binding: &BindingV1) -> Digest256 {
    #[derive(Serialize)]
    struct CredFingerprint<'a> {
        provider: RelayProvider,
        wire_version: u32,
        parameters: &'a ProviderParameters,
    }
    let payload = serde_json::to_vec(&CredFingerprint {
        provider: binding.provider,
        wire_version: binding.wire_version,
        parameters: &binding.parameters,
    })
    .unwrap_or_default();
    subscription_digest(&payload)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveRelayBindingSnapshot {
    pub binding_id: PublisherId,
    pub profile_identity: ProfileIdentity,
    pub outbound_digest: Digest256,
    pub binding_digest: Digest256,
    pub effective_expires_at: i64,
}

/// Authoritative commit-point withdrawal check for pending or active leases: withdraws on
/// `DirectOnly`, empty/expired manifest, removed `binding_id`, changed matched profile or
/// outbound digest, rotated provider credentials, or changed effective deadline.
#[must_use]
pub fn should_withdraw_active_binding(
    active: &ActiveRelayBindingSnapshot,
    next_sub: &StoredMobileSubscription,
    next_manifest: Option<&StoredRelayManifest>,
    now_unix: i64,
) -> bool {
    let Some(envelope) = next_manifest else {
        return true;
    };
    if !envelope.is_valid_at(now_unix) {
        return true;
    }
    let Ok(matched) = match_profile_bindings(
        &envelope.manifest,
        next_sub.content.as_bytes(),
        &active.profile_identity,
        &active.outbound_digest,
        now_unix,
    ) else {
        return true;
    };
    let Some(matched) = matched else {
        return true;
    };
    let Some(next_binding) = matched
        .transports
        .iter()
        .find(|b| b.binding_id == active.binding_id)
    else {
        return true;
    };
    if binding_credentials_digest(next_binding) != active.binding_digest {
        return true;
    }
    let next_effective_expires = next_binding.expires_at.min(envelope.manifest.expires_at);
    next_effective_expires <= now_unix || next_effective_expires != active.effective_expires_at
}

/// Patches the exact `target_tag` (or routed proxy outbound) inside BOTH `spec.config_json`
/// and `spec.preflight_config_json` via [`apply_path`], verifying both `expected_identity` and
/// `expected_outbound_digest` before patching.
pub fn patch_session_spec_for_relay(
    mut spec: XraySessionSpec,
    target_tag: Option<&str>,
    expected_identity: &ProfileIdentity,
    expected_outbound_digest: &Digest256,
    selected_path: &RelayPath,
    prepared_relay: Option<&PreparedRelay>,
) -> Result<XraySessionSpec, RelayPlanError> {
    if matches!(selected_path, RelayPath::Direct) {
        return Ok(spec);
    }
    let resolved_tag = target_tag
        .map(str::to_string)
        .or_else(|| {
            resolve_routed_outbound(&spec.config_json, None, spec.active_outbound.as_deref())
                .map(|(tag, _)| tag)
        })
        .ok_or_else(|| {
            RelayPlanError::Patch(
                "Relay requires a pinned outbound route; ambiguous balancer routes are disallowed"
                    .to_string(),
            )
        })?;
    spec.config_json = patch_config_json(
        &spec.config_json,
        Some(&resolved_tag),
        expected_identity,
        expected_outbound_digest,
        selected_path,
        prepared_relay,
    )?;
    spec.preflight_config_json = patch_config_json(
        &spec.preflight_config_json,
        Some(&resolved_tag),
        expected_identity,
        expected_outbound_digest,
        selected_path,
        prepared_relay,
    )?;
    spec.active_outbound = Some(resolved_tag);
    // Candidate bandwidth was proved before launch. Check the working engine with
    // small HTTPS responses over the very same authenticated outbound.
    spec.relay_egress_targets = proxy_core::xray::connect::PROBE_TARGETS
        .iter()
        .filter(|target| target.min_bytes.is_none())
        .rev()
        .map(|target| RelayEgressTarget {
            url: target.url.to_string(),
            expected_status: target.expect_status,
        })
        .collect();
    Ok(spec)
}

fn patch_config_json(
    config_json: &str,
    active_tag: Option<&str>,
    expected_identity: &ProfileIdentity,
    expected_outbound_digest: &Digest256,
    selected_path: &RelayPath,
    prepared_relay: Option<&PreparedRelay>,
) -> Result<String, RelayPlanError> {
    let mut root: Value =
        serde_json::from_str(config_json).map_err(|e| RelayPlanError::Patch(e.to_string()))?;
    if config_routes_via_balancer(&root) {
        return Err(RelayPlanError::Patch(
            "Cannot apply relay to unpinned balancer route".to_string(),
        ));
    }
    let outbounds = root
        .get_mut("outbounds")
        .and_then(Value::as_array_mut)
        .ok_or_else(|| RelayPlanError::Patch("Xray config missing outbounds array".to_string()))?;

    let target = outbounds
        .iter_mut()
        .find(|outbound| {
            let tag = tag_of(outbound);
            match active_tag {
                Some(wanted) => tag == Some(wanted),
                None => tag.is_some_and(|t| t.starts_with(PROXY_SELECTOR)),
            }
        })
        .ok_or_else(|| RelayPlanError::Patch("Active proxy outbound not found".to_string()))?;

    let actual_digest = outbound_digest(target)?;
    if &actual_digest != expected_outbound_digest {
        return Err(RelayPlanError::Relay(RelayError::IdentityMismatch));
    }

    let patched = apply_path(target, expected_identity, selected_path, prepared_relay)?;
    *target = patched;
    // Strip burstObservatory on Android relay configs so unread parallel probes
    // never contend with RelayEgressPlan or user traffic on Telemost SFU links.
    if let Some(object) = root.as_object_mut() {
        object.remove("burstObservatory");
    }
    serde_json::to_string(&root).map_err(|e| RelayPlanError::Patch(e.to_string()))
}

#[cfg(test)]
pub(in crate::mobile) mod tests {
    use super::*;
    use crate::mobile::{
        build_android_config_preview, build_android_session_spec_for, AndroidRouting,
    };
    use proxy_core::relay::{
        parse_manifest_v1, profile_fingerprint_from_link, subscription_digest,
    };
    use serde_json::json;

    const FIXTURE_V1_JSON: &str =
        include_str!("../../../../../crates/proxy-core/tests/relay/fixture_v1.json");

    pub(in crate::mobile) fn load_fixture() -> (String, StoredRelayManifest, i64) {
        let fixture: Value = serde_json::from_str(FIXTURE_V1_JSON).expect("fixture json");
        let link = fixture["raw_subscription_body"]
            .as_str()
            .expect("raw_subscription_body")
            .to_string();
        let raw_manifest = serde_json::to_string(&fixture["manifest_v1"]).expect("manifest json");
        let parsed = parse_manifest_v1(raw_manifest.as_bytes()).expect("manifest parses");
        let now_unix = fixture["now_unix"]
            .as_i64()
            .unwrap_or(parsed.manifest.expires_at - 60);
        let stored = StoredRelayManifest {
            source_url: "https://sub.example.invalid/sub".to_string(),
            origin: "https://sub.example.invalid".to_string(),
            raw_manifest_json: raw_manifest,
            raw_subscription_digest: subscription_digest(link.as_bytes()),
            manifest: parsed.manifest,
            updated_at_unix: now_unix,
        };
        (link, stored, now_unix)
    }

    pub(in crate::mobile) fn make_stored_sub(content: String) -> StoredMobileSubscription {
        let routing = AndroidRouting::default();
        let preview = build_android_config_preview(&content, 10808, None, None, false, &routing)
            .expect("preview");
        StoredMobileSubscription {
            content,
            port: 10808,
            preview,
            source_kind: "url".to_string(),
            subscription_url: Some("https://sub.example.invalid/sub".to_string()),
            selected_profile_tag: None,
        }
    }

    fn panel_subscription_fixture(download_override: bool) -> (String, StoredRelayManifest, i64) {
        let (link, mut manifest, now) = load_fixture();
        let (_, mut outbound) =
            proxy_core::protocol::vless::outbound_from_link(&link, "panel-profile").unwrap();
        let endpoint = &outbound["settings"]["vnext"][0];
        outbound["settings"] = json!({
            "address": endpoint["address"],
            "port": endpoint["port"],
            "id": endpoint["users"][0]["id"],
            "encryption": "none",
        });
        if download_override {
            outbound["streamSettings"]["xhttpSettings"]["extra"]["downloadSettings"] =
                json!({"address": "other.example.invalid"});
        }
        let body = json!({"outbounds": [outbound]}).to_string();
        let fingerprints =
            proxy_core::protocol::subscription_body::relay_profile_fingerprints(&body);
        let [fingerprint] = fingerprints.as_slice() else {
            panic!("fixture resolves to exactly one profile");
        };
        let digest = subscription_digest(body.as_bytes());
        manifest.raw_subscription_digest = digest.clone();
        manifest.manifest.subscription_digest = digest;
        manifest.manifest.profiles[0].profile_identity =
            Digest256::parse(fingerprint.profile_identity.as_str()).unwrap();
        manifest.manifest.profiles[0].outbound_digest = fingerprint.outbound_digest.clone();
        (body, manifest, now)
    }

    #[test]
    fn panel_subscription_builds_android_tun_and_plans_authenticated_relay() {
        let (body, manifest, now) = panel_subscription_fixture(false);
        let policy = TransportPolicy::default();
        let stored = make_stored_sub(body.clone());

        let spec =
            build_android_session_spec_for(&body, 10808, None, &AndroidRouting::default(), None)
                .expect("Android session from the stored panel JSON");
        let (_, identity, digest, _) =
            routed_outbound_fingerprint(&spec.config_json, None, spec.active_outbound.as_deref())
                .expect("routed panel profile");
        let planned = plan_mobile_relay(
            &stored,
            Some(&identity),
            Some(&digest),
            Some(&manifest),
            &policy,
            now,
        )
        .expect("Android relay plan from the stored panel JSON");

        assert_eq!(stored.preview.profile_count, 1);
        assert_eq!(planned.fingerprint.profile_identity, identity);
        assert_eq!(planned.fingerprint.outbound_digest, digest);
        assert!(planned
            .paths
            .iter()
            .any(|path| matches!(path, RelayPath::Relay { .. })));
    }

    #[test]
    fn panel_subscription_with_download_override_stays_direct_only_on_android() {
        let (body, manifest, now) = panel_subscription_fixture(true);
        let stored = make_stored_sub(body);

        let planned = plan_mobile_relay(
            &stored,
            None,
            None,
            Some(&manifest),
            &TransportPolicy::default(),
            now,
        )
        .expect("Android can plan Direct for the panel profile");

        assert_eq!(planned.paths, vec![RelayPath::Direct]);
        assert_eq!(
            planned.fingerprint.relay_eligibility,
            proxy_core::relay::RelayEligibility::Ineligible(
                proxy_core::relay::IneligibleReason::XhttpDownloadSettings,
            ),
        );
    }

    #[test]
    fn panel_subscription_disallows_relay_when_a_duplicate_has_a_raw_override() {
        let (eligible, mut manifest, now) = panel_subscription_fixture(false);
        let (overridden, _, _) = panel_subscription_fixture(true);
        let eligible: Value = serde_json::from_str(&eligible).unwrap();
        let overridden: Value = serde_json::from_str(&overridden).unwrap();

        for documents in [[&eligible, &overridden], [&overridden, &eligible]] {
            let body = serde_json::to_string(&documents).unwrap();
            let profiles = relay_profile_fingerprints(&body);
            let [first, second] = profiles.as_slice() else {
                panic!("fixture contains two raw profiles");
            };
            assert_eq!(first.profile_identity, second.profile_identity);
            assert_eq!(first.outbound_digest, second.outbound_digest);
            let digest = subscription_digest(body.as_bytes());
            manifest.manifest.subscription_digest = digest.clone();
            manifest.raw_subscription_digest = digest;
            let stored = make_stored_sub(body);

            let planned = plan_mobile_relay(
                &stored,
                Some(&first.profile_identity),
                Some(&first.outbound_digest),
                Some(&manifest),
                &TransportPolicy::default(),
                now,
            )
            .unwrap();

            assert_eq!(planned.paths, vec![RelayPath::Direct]);
        }
    }

    #[test]
    fn fixture_plans_relay_and_patches_session_spec() {
        let (link, manifest, now_unix) = load_fixture();
        let stored = make_stored_sub(link.clone());
        let policy = TransportPolicy::Auto {
            ordered_binding_ids: Vec::new(),
        };

        let routing = AndroidRouting::default();
        let spec = build_android_session_spec_for(&link, 10808, None, &routing, None)
            .expect("session spec");
        let (routed_tag, expected_id, expected_digest, _) =
            routed_outbound_fingerprint(&spec.config_json, None, spec.active_outbound.as_deref())
                .expect("routed fingerprint");

        let planned = plan_mobile_relay(
            &stored,
            Some(&expected_id),
            Some(&expected_digest),
            Some(&manifest),
            &policy,
            now_unix,
        )
        .expect("plan succeeds");
        assert!(planned
            .paths
            .iter()
            .any(|p| matches!(p, RelayPath::Relay { .. })));

        let relay_path = planned
            .paths
            .iter()
            .find(|p| matches!(p, RelayPath::Relay { .. }))
            .expect("relay path");
        let RelayPath::Relay { binding_id } = relay_path else {
            unreachable!();
        };
        let binding = planned.binding_for(binding_id).expect("binding present");
        let request_json = build_prepare_request_json(3, binding, 8000).expect("request json");
        let request_val: Value = serde_json::from_str(&request_json).expect("valid json");
        assert_eq!(request_val["version"], 1);
        assert_eq!(request_val["generation"], 3);
        assert_eq!(request_val["binding_id"], binding_id.as_str());
        assert_eq!(request_val["deadline_ms"], 8000);

        let prepared = PreparedRelay {
            generation: 3,
            lease_id: "11".to_string(),
            loopback_port: 43210,
            physical_endpoints: vec!["1.2.3.4:443".to_string()],
        };
        let patched = patch_session_spec_for_relay(
            spec.clone(),
            Some(&routed_tag),
            &planned.fingerprint.profile_identity,
            &planned.fingerprint.outbound_digest,
            relay_path,
            Some(&prepared),
        )
        .expect("patch succeeds");

        assert_eq!(patched.session_id, spec.session_id);
        let ready_wire = serde_json::to_value(&patched).expect("session on the Android wire");
        let probes = ready_wire["relayEgressTargets"]
            .as_array()
            .expect("relay probe endpoints");
        assert_eq!(probes.len(), 3);
        assert!(probes
            .iter()
            .all(|target| target["url"].as_str().unwrap().starts_with("https://")));
        assert!(serde_json::to_value(&spec)
            .unwrap()
            .get("relayEgressTargets")
            .is_none());
        for raw in [&patched.config_json, &patched.preflight_config_json] {
            let root: Value = serde_json::from_str(raw).expect("json");
            let proxy = root["outbounds"]
                .as_array()
                .expect("outbounds")
                .iter()
                .find(|o| o["tag"] == routed_tag.as_str())
                .expect("proxy outbound");
            assert_eq!(proxy["settings"]["vnext"][0]["address"], json!("127.0.0.1"));
            assert_eq!(proxy["settings"]["vnext"][0]["port"], json!(43210));
        }
    }

    #[test]
    fn binding_repro_same_identity_different_digest_targets_exact_routed_outbound() {
        let (link_a, mut manifest, now_unix) = load_fixture();
        let link_a = link_a.trim().to_string();
        let link_b = link_a.replace("host=edge.example.invalid", "host=another.example.invalid");
        let body = format!("{link_a}\n{link_b}\n");
        let stored = make_stored_sub(body.clone());

        let routing = AndroidRouting::default();
        let spec =
            build_android_session_spec_for(&body, 10808, Some("proxy-xhttp-2"), &routing, None)
                .expect("session spec");

        let (routed_tag, chosen_id, chosen_digest, chosen_outbound) = routed_outbound_fingerprint(
            &spec.config_json,
            Some("proxy-xhttp-2"),
            spec.active_outbound.as_deref(),
        )
        .expect("routed fingerprint");
        assert_eq!(routed_tag, "proxy-xhttp-2");
        assert_eq!(
            chosen_outbound["streamSettings"]["xhttpSettings"]["host"],
            "another.example.invalid"
        );

        let fp_a = profile_fingerprint_from_link(&link_a).unwrap();
        let fp_b = profile_fingerprint_from_link(&link_b).unwrap();
        assert_eq!(fp_a.profile_identity, fp_b.profile_identity);
        assert_ne!(fp_a.outbound_digest, fp_b.outbound_digest);
        assert_eq!(chosen_digest, fp_b.outbound_digest);

        manifest.manifest.subscription_digest = subscription_digest(body.as_bytes());
        let planned_unmatched = plan_mobile_relay(
            &stored,
            Some(&chosen_id),
            Some(&chosen_digest),
            Some(&manifest),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            now_unix,
        )
        .expect("auto plan");
        assert_eq!(planned_unmatched.matched, None);
        assert_eq!(planned_unmatched.paths, vec![RelayPath::Direct]);

        manifest.manifest.profiles[0].outbound_digest = fp_b.outbound_digest.clone();
        let planned_b = plan_mobile_relay(
            &stored,
            Some(&chosen_id),
            Some(&chosen_digest),
            Some(&manifest),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            now_unix,
        )
        .expect("plan b");
        let relay_path = planned_b
            .paths
            .iter()
            .find(|p| matches!(p, RelayPath::Relay { .. }))
            .expect("relay path for proxy-xhttp-2");
        let patched = patch_session_spec_for_relay(
            spec,
            Some(&routed_tag),
            &planned_b.fingerprint.profile_identity,
            &planned_b.fingerprint.outbound_digest,
            relay_path,
            Some(&PreparedRelay {
                generation: 7,
                lease_id: "11".into(),
                loopback_port: 12345,
                physical_endpoints: Vec::new(),
            }),
        )
        .expect("patch proxy-xhttp-2");
        let root: Value = serde_json::from_str(&patched.config_json).unwrap();
        let addr_of = |tag: &str| {
            root["outbounds"]
                .as_array()
                .unwrap()
                .iter()
                .find(|o| o["tag"] == tag)
                .unwrap()
                .pointer("/settings/vnext/0/address")
                .unwrap()
                .as_str()
                .unwrap()
                .to_string()
        };
        assert_eq!(addr_of("proxy-xhttp-1"), "relay-edge.example.invalid");
        assert_eq!(addr_of("proxy-xhttp-2"), "127.0.0.1");
    }

    #[test]
    fn auto_falls_back_to_direct_when_manifest_expired_and_require_fails() {
        let (link, manifest, _) = load_fixture();
        let stored = make_stored_sub(link);
        let expired_now = manifest.manifest.expires_at + 10;

        let auto_plan = plan_mobile_relay(
            &stored,
            None,
            None,
            Some(&manifest),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            expired_now,
        )
        .expect("auto falls back");
        assert_eq!(auto_plan.paths, vec![RelayPath::Direct]);

        let require_id = manifest.manifest.profiles[0].transports[0]
            .binding_id
            .clone();
        let err = plan_mobile_relay(
            &stored,
            None,
            None,
            Some(&manifest),
            &TransportPolicy::Require {
                binding_id: require_id,
            },
            expired_now,
        )
        .expect_err("require must fail on expired manifest");
        assert!(matches!(err, RelayPlanError::Relay(_)));
    }

    #[test]
    fn rejects_new_relay_deadline_after_wall_clock_rollback() {
        let (_, manifest, watermark) = load_fixture();
        let binding = &manifest.manifest.profiles[0].transports[0];
        let rolled_back_wall_ms = u64::try_from(watermark).unwrap() * 1_000 - 1;

        let deadline = binding_deadline_ms(binding, watermark, rolled_back_wall_ms, 800);

        assert_eq!(deadline, None);
    }

    #[test]
    fn effective_ttl_and_selective_withdrawal_follow_contract() {
        let (link, mut manifest, now_unix) = load_fixture();
        let stored = make_stored_sub(link);
        let planned = plan_mobile_relay(
            &stored,
            None,
            None,
            Some(&manifest),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            now_unix,
        )
        .expect("plan");
        let binding = &planned.matched.as_ref().unwrap().transports[0];
        let expiry = u64::try_from(binding.expires_at).unwrap() * 1_000;
        assert_eq!(
            binding_deadline_ms(binding, now_unix, expiry - 5, 800),
            Some(805)
        );
        assert_eq!(binding_deadline_ms(binding, now_unix, expiry, 800), None);
        assert_eq!(
            binding_deadline_ms(binding, binding.expires_at, expiry - 5, 800),
            None
        );

        // Same binding present -> do NOT withdraw running lease.
        assert!(!should_withdraw_active_relay(
            &binding.binding_id,
            Some(&manifest)
        ));
        // Downgraded to DirectOnly -> withdraw active lease.
        assert!(should_withdraw_active_relay(&binding.binding_id, None));
        // Binding removed from manifest -> withdraw ONLY stale lease.
        manifest.manifest.profiles[0]
            .transports
            .retain(|b| b.binding_id != binding.binding_id);
        assert!(should_withdraw_active_relay(
            &binding.binding_id,
            Some(&manifest)
        ));
    }

    #[test]
    fn withdraw_active_binding_catches_credential_profile_and_shortened_expiry_mutations() {
        let (link, manifest, now_unix) = load_fixture();
        let stored = make_stored_sub(link.clone());
        let planned = plan_mobile_relay(
            &stored,
            None,
            None,
            Some(&manifest),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            now_unix,
        )
        .expect("plan");
        let binding = &planned.matched.as_ref().unwrap().transports[0];
        let snap = ActiveRelayBindingSnapshot {
            binding_id: binding.binding_id.clone(),
            profile_identity: planned.fingerprint.profile_identity.clone(),
            outbound_digest: planned.fingerprint.outbound_digest.clone(),
            binding_digest: binding_credentials_digest(binding),
            effective_expires_at: binding.expires_at.min(manifest.manifest.expires_at),
        };

        assert!(!should_withdraw_active_binding(
            &snap,
            &stored,
            Some(&manifest),
            now_unix
        ));
        assert!(should_withdraw_active_binding(
            &snap, &stored, None, now_unix
        ));

        // Same binding_id, shortened 1s manifest deadline -> MUST withdraw!
        let mut shortened = manifest.clone();
        shortened.manifest.revision += 1;
        shortened.manifest.expires_at = now_unix + 1;
        assert!(should_withdraw_active_binding(
            &snap,
            &stored,
            Some(&shortened),
            now_unix
        ));

        // Same binding_id and expiry, mutated provider credential -> MUST withdraw!
        let mut rotated_creds = manifest.clone();
        rotated_creds.manifest.revision += 1;
        if let ProviderParameters::VkTurn(ref mut vk) =
            rotated_creds.manifest.profiles[0].transports[0].parameters
        {
            vk.turnable_client.call_id = "rotated-call-id-002".to_string();
        }
        assert!(should_withdraw_active_binding(
            &snap,
            &stored,
            Some(&rotated_creds),
            now_unix
        ));

        // Same binding_id, different outbound digest in subscription body -> MUST withdraw!
        let mut alt_link = link.replace("mode=stream-up", "mode=packet-up");
        if alt_link == link {
            alt_link = format!("{link}\n#changed");
        }
        let other_sub = make_stored_sub(alt_link);
        assert!(should_withdraw_active_binding(
            &snap,
            &other_sub,
            Some(&manifest),
            now_unix
        ));
    }

    #[test]
    fn unpinned_balancer_route_declines_ambiguity_until_pinned_to_verified_outbound() {
        let (link_a, manifest, now_unix) = load_fixture();
        let link_b = link_a.replace("edge.example.invalid", "edge2.example.invalid");
        let combined_body = format!("{link_a}\n{link_b}\n");

        let unpinned_spec = build_android_session_spec_for(
            &combined_body,
            12_334,
            None,
            &AndroidRouting::default(),
            None,
        )
        .expect("build unpinned balancer spec");
        assert!(
            routed_outbound_fingerprint(
                &unpinned_spec.config_json,
                None,
                unpinned_spec.active_outbound.as_deref(),
            )
            .is_none(),
            "ambiguous balancer config must decline relay rather than picking first outbound only"
        );

        let mut manifest_for_pool = manifest.clone();
        manifest_for_pool.manifest.subscription_digest =
            subscription_digest(combined_body.as_bytes());

        let stored = make_stored_sub(combined_body.clone());
        let fp_a = profile_fingerprint_from_link(&link_a).unwrap();
        let planned = plan_mobile_relay(
            &stored,
            Some(&fp_a.profile_identity),
            Some(&fp_a.outbound_digest),
            Some(&manifest_for_pool),
            &TransportPolicy::Auto {
                ordered_binding_ids: Vec::new(),
            },
            now_unix,
        )
        .unwrap();
        let relay_path = planned
            .paths
            .iter()
            .find(|p| matches!(p, RelayPath::Relay { .. }))
            .unwrap();
        let relay = PreparedRelay {
            generation: 7,
            lease_id: "11".into(),
            loopback_port: 12_345,
            physical_endpoints: Vec::new(),
        };
        assert!(matches!(
            patch_session_spec_for_relay(
                unpinned_spec,
                Some("proxy-xhttp-1"),
                &fp_a.profile_identity,
                &fp_a.outbound_digest,
                relay_path,
                Some(&relay),
            ),
            Err(RelayPlanError::Patch(_))
        ));

        // Explicit pinned spec routes 100% of proxy traffic through the single verified outbound.
        let pinned_spec = build_android_session_spec_for(
            &combined_body,
            12_334,
            Some("proxy-xhttp-1"),
            &AndroidRouting::default(),
            None,
        )
        .expect("build pinned spec");
        let (tag, identity, digest, _) = routed_outbound_fingerprint(
            &pinned_spec.config_json,
            Some("proxy-xhttp-1"),
            pinned_spec.active_outbound.as_deref(),
        )
        .unwrap();
        let patched = patch_session_spec_for_relay(
            pinned_spec,
            Some(&tag),
            &identity,
            &digest,
            relay_path,
            Some(&relay),
        )
        .unwrap();
        let root: Value = serde_json::from_str(&patched.config_json).unwrap();
        assert!(!config_routes_via_balancer(&root));
        assert_eq!(patched.active_outbound.as_deref(), Some("proxy-xhttp-1"));
    }
}
