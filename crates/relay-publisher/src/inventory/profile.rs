use proxy_core::protocol::subscription_body::parse_subscription;
use proxy_core::relay::{
    canonical_outbound_from_link, inspect_raw_panel_json_eligibility,
    inspect_raw_vless_eligibility, outbound_digest, subscription_digest, Digest256,
};
use proxy_core::xray::connect::plan::profile_identity;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};

use crate::{authority::MAX_BODY_BYTES, Error};

pub(super) type ProfileKey = (String, Digest256);

/// Describes the exact subscription body using the publisher's own eligibility rules.
pub fn describe_subscription(input: impl Read, output: impl Write) -> Result<(), Error> {
    let mut body = Vec::new();
    input
        .take(MAX_BODY_BYTES as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|_| Error::SubscriptionInput)?;
    if body.len() > MAX_BODY_BYTES || std::str::from_utf8(&body).is_err() {
        return Err(Error::SubscriptionInput);
    }

    let mut eligible: Vec<_> = eligible_profiles(&body).into_iter().collect();
    eligible.sort_unstable();
    let profiles: Vec<_> = eligible
        .into_iter()
        .map(
            |(identity, digest)| json!({ "profile_identity": identity, "outbound_digest": digest }),
        )
        .collect();
    serde_json::to_writer_pretty(
        output,
        &json!({ "subscription_digest": subscription_digest(&body), "profiles": profiles }),
    )
    .map_err(|_| Error::SubscriptionOutput)
}

pub(super) fn eligible_profiles(body: &[u8]) -> HashSet<ProfileKey> {
    let Ok(raw) = std::str::from_utf8(body) else {
        return HashSet::new();
    };
    if raw.trim_start().starts_with(['[', '{']) {
        let candidates = panel_candidates(raw);
        return parse_subscription(raw)
            .0
            .iter()
            .filter_map(|link| fingerprint(link))
            .filter_map(|(key, eligible)| {
                (eligible && candidates.get(&key) == Some(&true)).then_some(key)
            })
            .collect();
    }
    let mut candidates = HashMap::new();
    for (key, eligible) in parse_subscription(raw)
        .0
        .iter()
        .filter_map(|link| fingerprint(link))
    {
        candidates
            .entry(key)
            .and_modify(|current| *current = false)
            .or_insert(eligible);
    }
    candidates
        .into_iter()
        .filter_map(|(key, eligible)| eligible.then_some(key))
        .collect()
}

fn panel_candidates(raw: &str) -> HashMap<ProfileKey, bool> {
    let Ok(panel) = serde_json::from_str::<Value>(raw) else {
        return HashMap::new();
    };
    let documents = panel
        .as_array()
        .map_or(std::slice::from_ref(&panel), Vec::as_slice);
    let originals = documents
        .iter()
        .filter_map(|document| document["outbounds"].as_array())
        .flatten()
        .filter(|outbound| outbound["protocol"] == "vless");
    let mut candidates = HashMap::new();
    for raw_outbound in originals {
        let raw_eligible = inspect_raw_panel_json_eligibility(raw_outbound).is_eligible();
        let isolated_panel = json!({ "outbounds": [raw_outbound] }).to_string();
        for (key, normalized_eligible) in parse_subscription(&isolated_panel)
            .0
            .iter()
            .filter_map(|link| fingerprint(link))
        {
            let eligible = raw_eligible && normalized_eligible;
            // An Auto document can repeat a member also advertised as a single.
            // A conflicting raw representation disqualifies that pair.
            candidates
                .entry(key)
                .and_modify(|current| *current &= eligible)
                .or_insert(eligible);
        }
    }
    candidates
}

fn fingerprint(link: &str) -> Option<(ProfileKey, bool)> {
    let raw_eligible = inspect_raw_vless_eligibility(link).is_eligible();
    let outbound = canonical_outbound_from_link(link).ok()?;
    let identity = profile_identity(&outbound)?;
    let digest = outbound_digest(&outbound).ok()?;
    let pilot_mode = outbound
        .pointer("/streamSettings/xhttpSettings/mode")
        .and_then(Value::as_str)
        == Some("stream-up");
    Some((
        (identity.as_str().to_owned(), digest),
        raw_eligible && pilot_mode,
    ))
}
