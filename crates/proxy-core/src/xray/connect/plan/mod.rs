//! Pure carousel logic: candidate planner, overlay application, probe-core
//! config and verdict. canon.connect-carousel C2-C5. No I/O.

use serde_json::Value;

use super::overlay::{ConnectOverlay, ProfileIdentity, UtlsFingerprint};
use super::probe::{Candidate, CandidateOrigin, PROBE_MAX_CANDIDATES};

mod apply;
mod probe_config;
mod verdict;

pub use apply::{apply_overlay, effective_overlay};

pub use probe_config::{
    build_probe_config, probe_inbound_tag, probe_outbound_tag, probe_port, ProbeConfigError,
    PROBE_FRAG_PREFIX, PROBE_INBOUND_PREFIX, PROBE_OUTBOUND_PREFIX,
};
pub use verdict::{candidate_passes, session_egress_proven, verdict};

/// Alternate fingerprints in preference order (never `random*`: xray rolls
/// those once per process). canon.connect-carousel C3/C4.
const FINGERPRINT_ALTERNATES: [UtlsFingerprint; 5] = [
    UtlsFingerprint::Firefox,
    UtlsFingerprint::Chrome,
    UtlsFingerprint::Safari,
    UtlsFingerprint::Edge,
    UtlsFingerprint::Ios,
];

fn with_fp(fingerprint: UtlsFingerprint) -> ConnectOverlay {
    ConnectOverlay {
        fingerprint: Some(fingerprint),
        ..Default::default()
    }
}

/// Which knobs the planner may use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PlanScope {
    /// All knobs (C3/C4): the transport tuning profile is `Off`.
    #[default]
    Full,
    /// Only uTLS fingerprint alternates: the user chose a transport tuning
    /// profile (C8, user intent wins for transport knobs), but a fingerprint the
    /// pinned Xray cannot use against the server must still be recoverable.
    FingerprintOnly,
}

/// Plans the ordered candidates for one profile outbound
/// (canon.connect-carousel C4): last-good, profile verbatim, `K_FRAG`,
/// `K_XMUX`+`K_KEEPALIVE`, first alternate fingerprint, that fingerprint +
/// `K_FRAG`, then the remaining alternates. Knobs that do not apply to the
/// outbound are dropped, no-op and duplicate candidates removed, and the list
/// is capped at [`PROBE_MAX_CANDIDATES`]. Deterministic.
#[must_use]
pub fn plan_candidates(
    profile_outbound: &Value,
    last_good: Option<&ConnectOverlay>,
) -> Vec<Candidate> {
    plan_candidates_scoped(profile_outbound, last_good, PlanScope::Full)
}

/// [`plan_candidates`] restricted by `scope`. `FingerprintOnly`: last-good
/// (reduced to its fingerprint), profile verbatim, then each alternate alone.
#[must_use]
pub fn plan_candidates_scoped(
    profile_outbound: &Value,
    last_good: Option<&ConnectOverlay>,
    scope: PlanScope,
) -> Vec<Candidate> {
    let own_fp = apply::profile_fingerprint(profile_outbound);
    let mut alternates = FINGERPRINT_ALTERNATES
        .into_iter()
        .filter(|fp| !own_fp.is_some_and(|own| own.eq_ignore_ascii_case(fp.as_xray_str())));

    let frag = ConnectOverlay {
        hello_fragment: true,
        ..Default::default()
    };
    let mut ordered: Vec<(ConnectOverlay, CandidateOrigin)> = Vec::new();
    if let Some(last_good) = last_good {
        let stored = match scope {
            PlanScope::Full => *last_good,
            PlanScope::FingerprintOnly => ConnectOverlay {
                fingerprint: last_good.fingerprint,
                ..Default::default()
            },
        };
        ordered.push((stored, CandidateOrigin::LastGood));
    }
    ordered.push((ConnectOverlay::default(), CandidateOrigin::Profile));
    if scope == PlanScope::FingerprintOnly {
        ordered.extend(alternates.map(|fp| (with_fp(fp), CandidateOrigin::Supplement)));
        return dedupe_and_cap(profile_outbound, ordered);
    }
    ordered.push((frag, CandidateOrigin::Supplement));
    ordered.push((
        ConnectOverlay {
            xhttp_xmux: true,
            tcp_keepalive: true,
            ..Default::default()
        },
        CandidateOrigin::Supplement,
    ));
    if let Some(first) = alternates.next() {
        ordered.push((with_fp(first), CandidateOrigin::Supplement));
        ordered.push((
            ConnectOverlay {
                hello_fragment: true,
                ..with_fp(first)
            },
            CandidateOrigin::Supplement,
        ));
    }
    ordered.extend(alternates.map(|fp| (with_fp(fp), CandidateOrigin::Supplement)));
    dedupe_and_cap(profile_outbound, ordered)
}

fn dedupe_and_cap(
    profile_outbound: &Value,
    ordered: Vec<(ConnectOverlay, CandidateOrigin)>,
) -> Vec<Candidate> {
    let mut candidates: Vec<Candidate> = Vec::new();
    for (overlay, origin) in ordered {
        let effective = effective_overlay(profile_outbound, &overlay);
        // A no-op supplement duplicates the verbatim candidate.
        if origin == CandidateOrigin::Supplement && effective.is_verbatim() {
            continue;
        }
        if candidates.iter().any(|c| c.overlay == effective) {
            continue;
        }
        let Ok(index) = u8::try_from(candidates.len()) else {
            break;
        };
        candidates.push(Candidate {
            index,
            overlay: effective,
            origin,
        });
        if candidates.len() >= PROBE_MAX_CANDIDATES {
            break;
        }
    }
    candidates
}

/// Store key for a built profile outbound; `None` when it lacks the address,
/// port or user id. Uses the contract constructor so the hash cannot drift.
#[must_use]
pub fn profile_identity(outbound: &Value) -> Option<ProfileIdentity> {
    let server = outbound.pointer("/settings/vnext/0")?;
    let address = server.get("address")?.as_str()?;
    let port = u16::try_from(server.get("port")?.as_u64()?).ok()?;
    let user_id = server.pointer("/users/0/id")?.as_str()?;

    let security = apply::security(outbound);
    let network = apply::network(outbound);
    let str_at = |pointer: &str| {
        outbound
            .pointer(pointer)
            .and_then(Value::as_str)
            .unwrap_or_default()
    };
    let server_name = match security {
        "reality" => str_at("/streamSettings/realitySettings/serverName"),
        "tls" => str_at("/streamSettings/tlsSettings/serverName"),
        _ => "",
    };
    let path = match network {
        "xhttp" => str_at("/streamSettings/xhttpSettings/path"),
        "ws" => str_at("/streamSettings/wsSettings/path"),
        _ => "",
    };
    Some(ProfileIdentity::from_parts(
        address,
        port,
        user_id,
        security,
        server_name,
        network,
        path,
    ))
}
