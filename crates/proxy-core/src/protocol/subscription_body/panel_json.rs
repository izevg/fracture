//! Import the supported portion of a 3x-ui JSON subscription into local profiles.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::{Host, Url};
use uuid::Uuid;

use crate::protocol::vless::outbound_from_link;
use crate::relay::{
    inspect_raw_panel_json_eligibility, profile_fingerprint_from_link, ProfileFingerprint,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServerAuto {
    pub(crate) fallback_index: usize,
    probe: Probe,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Probe {
    destination: String,
    interval: String,
    sampling: u8,
    timeout: String,
    http_method: String,
}

impl ServerAuto {
    pub(crate) fn apply_probe(&self, cfg: &mut Value) {
        let connectivity = cfg["burstObservatory"]["pingConfig"]["connectivity"].clone();
        cfg["burstObservatory"]["pingConfig"] = json!(self.probe);
        // The local connectivity check can dial directly. Keep Fracture's URL.
        cfg["burstObservatory"]["pingConfig"]["connectivity"] = connectivity;
    }
}

type Endpoints = Vec<(String, Url)>;

pub(super) fn relay_fingerprints(raw: &str) -> Option<Vec<ProfileFingerprint>> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let documents = match &value {
        Value::Array(list) => list.as_slice(),
        Value::Object(_) => std::slice::from_ref(&value),
        _ => return None,
    };
    Some(
        documents
            .iter()
            .filter_map(|document| document["outbounds"].as_array())
            .flatten()
            .filter_map(|raw_outbound| {
                let (_, url) = parse_outbound(raw_outbound)?;
                let mut fingerprint = profile_fingerprint_from_link(url.as_str()).ok()?;
                let raw_eligibility = inspect_raw_panel_json_eligibility(raw_outbound);
                if !raw_eligibility.is_eligible() {
                    fingerprint.relay_eligibility = raw_eligibility;
                }
                Some(fingerprint)
            })
            .collect(),
    )
}

pub(super) fn decode(raw: &str) -> Option<(Vec<String>, Option<ServerAuto>)> {
    let value: Value = serde_json::from_str(raw).ok()?;
    let documents: Vec<&Value> = match &value {
        Value::Array(list) => list.iter().collect(),
        Value::Object(_) => vec![&value],
        _ => return None,
    };
    let mut singles = Vec::new();
    let mut autos = Vec::new();
    for document in documents {
        let Some(outbounds) = document["outbounds"].as_array() else {
            continue;
        };
        let mut endpoints = outbounds
            .iter()
            .filter_map(parse_outbound)
            .collect::<Vec<_>>();
        if let Some((members, fallback, probe)) = parse_auto(document, &endpoints) {
            autos.push((members, fallback, probe));
        } else if endpoints.len() == 1 && document.pointer("/routing/balancers").is_none() {
            let (_, mut url) = endpoints.pop().unwrap();
            url.set_fragment(document["remarks"].as_str().filter(|s| s.len() <= 120));
            if !singles.iter().any(|existing| same_profile(existing, &url)) {
                singles.push(url);
            }
        }
    }

    let mut policy = None;
    if let [(members, fallback, probe)] = autos.as_slice() {
        if singles.is_empty() {
            singles.extend(members.iter().cloned());
        }
        // Fracture's selector covers all generated proxy outbounds. Apply the
        // server pool only when it contains exactly those same profiles.
        if singles.len() == members.len()
            && members
                .iter()
                .all(|m| singles.iter().any(|s| same_profile(m, s)))
        {
            let fallback_index = singles.iter().position(|s| same_profile(s, fallback))?;
            policy = Some(ServerAuto {
                fallback_index,
                probe: probe.clone(),
            });
        }
    }
    Some((singles.into_iter().map(Into::into).collect(), policy))
}

fn same_profile(a: &Url, b: &Url) -> bool {
    // The remark is display-only. Every connection parameter must match.
    a[..url::Position::AfterQuery] == b[..url::Position::AfterQuery]
}

fn parse_auto(doc: &Value, endpoints: &Endpoints) -> Option<(Vec<Url>, Url, Probe)> {
    let [balancer] = doc.pointer("/routing/balancers")?.as_array()?.as_slice() else {
        return None;
    };
    let [rule] = doc.pointer("/routing/rules")?.as_array()?.as_slice() else {
        return None;
    };
    let tag = balancer["tag"].as_str()?;
    if rule["balancerTag"].as_str() != Some(tag)
        || rule["network"].as_str() != Some("tcp,udp")
        || rule
            .as_object()?
            .keys()
            .any(|k| !matches!(k.as_str(), "type" | "network" | "balancerTag"))
        || balancer.pointer("/strategy/type")?.as_str()? != "leastPing"
    {
        return None;
    }
    let selectors = balancer["selector"].as_array()?;
    if selectors.is_empty()
        || selectors
            .iter()
            .any(|s| s.as_str().is_none_or(str::is_empty))
        || doc
            .pointer("/burstObservatory/subjectSelector")?
            .as_array()?
            != selectors
    {
        return None;
    }
    let selected = |tag: &str| {
        selectors
            .iter()
            .any(|s| tag.starts_with(s.as_str().unwrap()))
    };
    let match_count = doc["outbounds"]
        .as_array()?
        .iter()
        .filter(|o| o["tag"].as_str().is_some_and(selected))
        .count();
    let members = endpoints
        .iter()
        .filter(|(tag, _)| selected(tag))
        .collect::<Vec<_>>();
    if members.len() < 2 || members.len() != match_count {
        return None;
    }
    for (i, (tag, url)) in members.iter().enumerate() {
        if members[..i]
            .iter()
            .any(|(t, u)| t == tag || same_profile(u, url))
        {
            return None;
        }
    }
    let fallback_tag = balancer["fallbackTag"].as_str()?;
    let fallback = members
        .iter()
        .find(|(tag, _)| tag == fallback_tag)?
        .1
        .clone();
    let probe: Probe =
        serde_json::from_value(doc.pointer("/burstObservatory/pingConfig")?.clone()).ok()?;
    let dest = Url::parse(&probe.destination).ok()?;
    let Host::Domain(host) = dest.host()? else {
        return None;
    };
    if dest.scheme() != "https"
        || !dest.username().is_empty()
        || dest.password().is_some()
        || dest.port().is_some()
        || !host.contains('.')
        || host.ends_with(".localhost")
        || host.ends_with(".local")
        || !(1..=10).contains(&probe.sampling)
        || !bounded_seconds(&probe.interval, 10, 3600)
        || !bounded_seconds(&probe.timeout, 1, 30)
        || !matches!(probe.http_method.as_str(), "HEAD" | "GET")
    {
        return None;
    }
    Some((
        members.into_iter().map(|(_, url)| url.clone()).collect(),
        fallback,
        probe,
    ))
}

fn bounded_seconds(value: &str, min: u16, max: u16) -> bool {
    let Some((unit_index, unit)) = value.char_indices().last() else {
        return false;
    };
    let scale = match unit {
        's' => 1,
        'm' => 60,
        'h' => 3600,
        _ => return false,
    };
    value[..unit_index]
        .parse::<u16>()
        .ok()
        .and_then(|n| n.checked_mul(scale))
        .is_some_and(|n| (min..=max).contains(&n))
}

fn safe_padding(value: &Value) -> bool {
    let valid = |n: u64| (1..=4096).contains(&n);
    if let Some(n) = value.as_u64() {
        return valid(n);
    }
    let Some(s) = value.as_str() else {
        return false;
    };
    if let Some((start, end)) = s.split_once('-') {
        return start
            .parse::<u64>()
            .ok()
            .zip(end.parse::<u64>().ok())
            .is_some_and(|(a, b)| a <= b && valid(a) && valid(b));
    }
    s.parse::<u64>().is_ok_and(valid)
}

fn parse_outbound(outbound: &Value) -> Option<(String, Url)> {
    let stream = &outbound["streamSettings"];
    let wire = &outbound["settings"];
    if outbound["protocol"] != "vless"
        || stream["network"] != "xhttp"
        || stream["security"] != "reality"
    {
        return None;
    }
    let address = wire["address"].as_str()?;
    let port = u16::try_from(wire["port"].as_u64()?)
        .ok()
        .filter(|p| *p != 0)?;
    let id = Uuid::parse_str(wire["id"].as_str()?).ok()?;
    if wire["encryption"]
        .as_str()
        .is_some_and(|e| !matches!(e, "" | "none"))
        || wire["flow"].as_str().is_some_and(|s| !s.is_empty())
    {
        return None;
    }
    let mut url = Url::parse("vless://invalid").ok()?;
    url.set_host(Some(address)).ok()?;
    url.set_username(&id.to_string()).ok()?;
    url.set_port(Some(port)).ok()?;

    let reality = &stream["realitySettings"];
    let xhttp = &stream["xhttpSettings"];
    let key = reality["publicKey"]
        .as_str()
        .or_else(|| reality["password"].as_str())?;
    if key.is_empty() {
        return None;
    }
    let mut query = url.query_pairs_mut();
    query
        .append_pair("type", "xhttp")
        .append_pair("security", "reality")
        .append_pair("pbk", key);
    if let Some(host) = xhttp["host"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| reality["serverName"].as_str().filter(|s| !s.is_empty()))
    {
        query.append_pair("host", host);
    }
    for (key, value) in [
        ("sni", &reality["serverName"]),
        ("fp", &reality["fingerprint"]),
        ("sid", &reality["shortId"]),
        ("spx", &reality["spiderX"]),
        ("mldsa65Verify", &reality["mldsa65Verify"]),
        ("mode", &xhttp["mode"]),
        ("path", &xhttp["path"]),
    ] {
        if let Some(value) = value.as_str().filter(|s| !s.is_empty()) {
            query.append_pair(key, value);
        }
    }
    let padding = &xhttp["extra"]["xPaddingBytes"];
    // Copy only bounded padding. Nested XHTTP transport options remain local.
    if safe_padding(padding) {
        query.append_pair("extra", &json!({"xPaddingBytes": padding}).to_string());
    }
    drop(query);
    outbound_from_link(url.as_str(), "").ok()?;
    Some((outbound["tag"].as_str()?.into(), url))
}
