use hyper::http::uri::{Authority, PathAndQuery};
use proxy_core::relay::{
    parse_manifest_v1, Digest256, ManifestV1, ProfileV1, PublisherId, MANIFEST_SCHEMA_VERSION_V1,
    MAX_MANIFEST_TTL_SECS,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::net::SocketAddr;
use std::time::{SystemTime, UNIX_EPOCH};

mod profile;
pub use profile::describe_subscription;
use profile::{eligible_profiles, ProfileKey};

#[cfg(test)]
mod tests;

const MAX_CONFIG_BYTES: usize = 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub listen: SocketAddr,
    pub upstream: SocketAddr,
    pub origin_host: String,
    pub ticket_ttl_secs: u64,
    subscriptions: Vec<Enrollment>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    subscriber_id: PublisherId,
    target: String,
    revision: u64,
    expires_at: i64,
    subscription_digest: Digest256,
    profiles: Vec<Value>,
}

pub struct Subscription {
    pub subscriber_id: PublisherId,
    pub target: String,
    pub snapshot: ManifestV1,
}

impl Config {
    pub fn parse(bytes: &[u8]) -> Result<Self, crate::Error> {
        if bytes.len() > MAX_CONFIG_BYTES {
            return Err(crate::Error::Config);
        }
        let config: Self = serde_json::from_slice(bytes).map_err(|_| crate::Error::Config)?;
        if !config.valid_origin() {
            return Err(crate::Error::Config);
        }
        Ok(config)
    }

    fn valid_origin(&self) -> bool {
        [self.listen, self.upstream]
            .into_iter()
            .all(|addr| addr.is_ipv4() && addr.ip().is_loopback() && addr.port() != 0)
            && self.listen != self.upstream
            && !self.origin_host.contains('@')
            && self.origin_host.parse::<Authority>().is_ok()
            && (1..=60).contains(&self.ticket_ttl_secs)
    }

    pub fn into_subscriptions(self) -> Result<HashMap<String, Subscription>, crate::Error> {
        let mut ids = HashSet::new();
        let mut subscriptions = HashMap::new();
        for entry in self.subscriptions {
            let subscription = entry.validate()?;
            if !ids.insert(subscription.subscriber_id.clone())
                || subscriptions
                    .insert(subscription.target.clone(), subscription)
                    .is_some()
            {
                return Err(crate::Error::Config);
            }
        }
        Ok(subscriptions)
    }
}

impl Enrollment {
    fn validate(self) -> Result<Subscription, crate::Error> {
        if !valid_target(&self.target) {
            return Err(crate::Error::Config);
        }
        let bytes = serde_json::to_vec(&json!({
            "schema_version": MANIFEST_SCHEMA_VERSION_V1,
            "revision": self.revision,
            "expires_at": self.expires_at,
            "subscription_digest": self.subscription_digest,
            "profiles": self.profiles,
        }))
        .map_err(|_| crate::Error::Config)?;
        let parsed = parse_manifest_v1(&bytes).map_err(|_| crate::Error::Config)?;
        if !parsed.skipped_bindings.is_empty()
            || parsed.manifest.profiles.iter().any(|profile| {
                profile
                    .transports
                    .iter()
                    .any(|transport| transport.expires_at != self.expires_at)
            })
        {
            return Err(crate::Error::Config);
        }
        Ok(Subscription {
            subscriber_id: self.subscriber_id,
            target: self.target,
            snapshot: parsed.manifest,
        })
    }
}

impl Subscription {
    pub fn is_current(&self, now: i64) -> bool {
        self.snapshot.expires_at > now
            && self.snapshot.expires_at <= now.saturating_add(MAX_MANIFEST_TTL_SECS)
    }

    pub fn manifest(&self, body: &[u8]) -> Result<Vec<u8>, crate::Error> {
        let eligible = eligible_profiles(body);
        let mut inventory_matches = HashMap::new();
        for profile in &self.snapshot.profiles {
            *inventory_matches.entry(profile_key(profile)).or_insert(0) += 1;
        }
        let mut manifest = self.snapshot.clone();
        manifest.profiles.retain(|profile| {
            let key = profile_key(profile);
            inventory_matches.get(&key) == Some(&1) && eligible.contains(&key)
        });
        serde_json::to_vec(&manifest).map_err(|_| crate::Error::Manifest)
    }
}

fn profile_key(profile: &ProfileV1) -> ProfileKey {
    (
        profile.profile_identity.as_str().to_owned(),
        profile.outbound_digest.clone(),
    )
}

fn valid_target(target: &str) -> bool {
    let Ok(parsed) = target.parse::<PathAndQuery>() else {
        return false;
    };
    let Some(path) = parsed.path().strip_prefix('/') else {
        return false;
    };
    target.len() <= 2048
        && !target.contains(['\\', '#'])
        && !path.starts_with("_fracture/")
        && path.split('/').all(|part| PublisherId::parse(part).is_ok())
}

pub fn unix_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|time| i64::try_from(time.as_secs()).ok())
        .unwrap_or_default()
}
