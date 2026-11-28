//! Whitelist and bypass rule models with basic validation.

use std::net::IpAddr;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::error::{IpcErrorKind, ProxyError, ValidationError};

/// Kind of routing rule target.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum RuleKind {
    Domain,
    Ip,
    Cidr,
}

/// Local whitelist entry: destinations managed by the application.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct WhitelistEntry {
    pub id: Uuid,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub value: String,
    pub kind: RuleKind,
}

/// Bypass entry: destinations that should route direct / skip OS proxy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct BypassEntry {
    pub id: Uuid,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    pub value: String,
    pub kind: RuleKind,
}

fn default_enabled() -> bool {
    true
}

impl WhitelistEntry {
    /// Creates a new enabled whitelist entry with a fresh UUID.
    pub fn new(value: impl Into<String>, kind: RuleKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: value.into(),
            kind,
        }
    }
}

impl BypassEntry {
    /// Creates a new enabled bypass entry with a fresh UUID.
    pub fn new(value: impl Into<String>, kind: RuleKind) -> Self {
        Self {
            id: Uuid::new_v4(),
            enabled: true,
            comment: None,
            value: value.into(),
            kind,
        }
    }
}

/// Validates a domain or wildcard domain pattern.
pub fn validate_domain(value: &str) -> Result<(), ValidationError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_empty",
            "Domain must not be empty",
        )
        .into());
    }

    let domain = trimmed.strip_prefix("*.").unwrap_or(trimmed);
    if domain.is_empty() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_invalid",
            "Wildcard domain must contain a suffix after '*.'",
        )
        .into());
    }

    let valid_label = |label: &str| {
        !label.is_empty()
            && label.len() <= 63
            && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
            && !label.starts_with('-')
            && !label.ends_with('-')
    };

    if domain.contains('/') {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_invalid",
            "Domain must not contain '/'",
        )
        .into());
    }

    if domain.starts_with('.') || domain.ends_with('.') || domain.contains("..") {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_invalid",
            "Domain has invalid dot placement",
        )
        .into());
    }

    if domain.chars().any(|c| c.is_whitespace()) {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_invalid",
            "Domain must not contain whitespace",
        )
        .into());
    }

    if domain.parse::<IpAddr>().is_ok() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_invalid",
            "Use the IP rule kind for IP addresses",
        )
        .into());
    }

    if !domain.split('.').all(valid_label) {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.domain_invalid",
            "Domain contains invalid labels",
        )
        .into());
    }

    Ok(())
}

/// Validates a single IPv4 or IPv6 address.
pub fn validate_ip(value: &str) -> Result<(), ValidationError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.ip_empty",
            "IP address must not be empty",
        )
        .into());
    }

    trimmed
        .parse::<IpAddr>()
        .map_err(|err: std::net::AddrParseError| {
            ValidationError::from(ProxyError::with_debug(
                IpcErrorKind::InvalidInput,
                "validation.ip_invalid",
                "Invalid IP address",
                err.to_string(),
            ))
        })?;

    if trimmed.contains('/') {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.ip_invalid",
            "Use the CIDR rule kind for network ranges",
        )
        .into());
    }

    Ok(())
}

/// Validates an IPv4 or IPv6 CIDR prefix.
pub fn validate_cidr(value: &str) -> Result<(), ValidationError> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.cidr_empty",
            "CIDR must not be empty",
        )
        .into());
    }

    let (network, prefix) = trimmed.split_once('/').ok_or_else(|| {
        ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.cidr_invalid",
            "CIDR must be in the form address/prefix",
        )
    })?;

    let ip: IpAddr = network
        .trim()
        .parse()
        .map_err(|err: std::net::AddrParseError| {
            ValidationError::from(ProxyError::with_debug(
                IpcErrorKind::InvalidInput,
                "validation.cidr_invalid",
                "Invalid network address in CIDR",
                err.to_string(),
            ))
        })?;

    let prefix_len: u8 = prefix
        .trim()
        .parse()
        .map_err(|err: std::num::ParseIntError| {
            ValidationError::from(ProxyError::with_debug(
                IpcErrorKind::InvalidInput,
                "validation.cidr_invalid",
                "Invalid CIDR prefix length",
                err.to_string(),
            ))
        })?;

    let max_prefix = match ip {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };

    if prefix_len > max_prefix {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.cidr_invalid",
            format!("Prefix length must be between 0 and {max_prefix}"),
        )
        .into());
    }

    Ok(())
}

/// Validates a whitelist entry according to its kind.
pub fn validate_whitelist_entry(entry: &WhitelistEntry) -> Result<(), ValidationError> {
    validate_entry_value(entry.kind, &entry.value)
}

/// Validates all enabled whitelist entries and rejects duplicate kind+value pairs.
pub fn validate_whitelist(whitelist: &[WhitelistEntry]) -> Result<(), ProxyError> {
    validate_rule_batch(
        whitelist.iter().filter(|entry| entry.enabled),
        validate_whitelist_entry,
        |entry| (entry.kind, entry.value.trim()),
        |entry| entry.id,
    )
}

/// Validates a bypass entry according to its kind.
pub fn validate_bypass_entry(entry: &BypassEntry) -> Result<(), ValidationError> {
    validate_entry_value(entry.kind, &entry.value)
}

/// Validates all enabled bypass entries and rejects duplicate kind+value pairs.
pub fn validate_bypass(bypass: &[BypassEntry]) -> Result<(), ProxyError> {
    validate_rule_batch(
        bypass.iter().filter(|entry| entry.enabled),
        validate_bypass_entry,
        |entry| (entry.kind, entry.value.trim()),
        |entry| entry.id,
    )
}

/// Validates a rule value for the given kind.
pub fn validate_entry(kind: RuleKind, value: &str) -> Result<(), ValidationError> {
    validate_entry_value(kind, value)
}

/// Rejects xray geo-data references (`geoip:`/`geosite:`): geo `.dat` files are not
/// bundled on any platform, so such rules could never resolve.
fn reject_geo_prefix(value: &str) -> Result<(), ValidationError> {
    let lowered = value.trim().to_ascii_lowercase();
    if lowered.starts_with("geoip:") || lowered.starts_with("geosite:") {
        return Err(ProxyError::with_kind(
            IpcErrorKind::InvalidInput,
            "validation.geo_unsupported",
            "geoip:/geosite: rules are not supported; geo data files are not bundled. \
             Use a domain, IP or CIDR rule instead",
        )
        .into());
    }
    Ok(())
}

fn validate_entry_value(kind: RuleKind, value: &str) -> Result<(), ValidationError> {
    reject_geo_prefix(value)?;
    match kind {
        RuleKind::Domain => validate_domain(value),
        RuleKind::Ip => validate_ip(value),
        RuleKind::Cidr => validate_cidr(value),
    }
}

fn validation_error_with_entry_id(entry_id: Uuid, error: ValidationError) -> ProxyError {
    let inner = error.into_proxy_error();
    ProxyError {
        kind: inner.kind,
        code: inner.code,
        user_message: inner.user_message,
        debug_context: Some(entry_id.to_string()),
        capabilities: inner.capabilities,
    }
}

fn validate_rule_batch<'a, E, V, F, K, I>(
    entries: impl Iterator<Item = &'a E>,
    validate_entry: V,
    key_for: F,
    entry_id: I,
) -> Result<(), ProxyError>
where
    E: 'a,
    V: Fn(&'a E) -> Result<(), ValidationError>,
    F: Fn(&'a E) -> K,
    I: Fn(&'a E) -> Uuid,
    K: Eq + std::hash::Hash,
{
    use std::collections::HashSet;

    let mut seen = HashSet::new();

    for entry in entries {
        let id = entry_id(entry);
        validate_entry(entry).map_err(|error| validation_error_with_entry_id(id, error))?;

        let key = key_for(entry);
        if !seen.insert(key) {
            return Err(ProxyError::with_debug(
                IpcErrorKind::InvalidInput,
                "validation.duplicate_rule",
                "Duplicate rule value among enabled entries",
                id.to_string(),
            ));
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_domain_accepts_simple_and_wildcard() {
        validate_domain("example.com").unwrap();
        validate_domain("*.example.com").unwrap();
    }

    #[test]
    fn validate_entry_rejects_geo_prefixes_for_every_kind() {
        for kind in [RuleKind::Domain, RuleKind::Ip, RuleKind::Cidr] {
            for value in ["geoip:cn", "geosite:google", " GeoSite:ru", "GEOIP:private"] {
                let err = validate_entry(kind, value).unwrap_err();
                assert!(
                    err.to_string().contains("geoip:/geosite:"),
                    "{kind:?} {value}: {err}"
                );
            }
        }
    }

    #[test]
    fn validate_whitelist_and_bypass_reject_geo_entries() {
        let wl = vec![WhitelistEntry::new("geosite:cn", RuleKind::Domain)];
        assert!(validate_whitelist(&wl).is_err());
        let bp = vec![BypassEntry::new("geoip:private", RuleKind::Ip)];
        assert!(validate_bypass(&bp).is_err());
    }

    #[test]
    fn validate_domain_rejects_empty_and_ip() {
        assert!(validate_domain("").is_err());
        assert!(validate_domain("127.0.0.1").is_err());
        assert!(validate_domain("*.").is_err());
    }

    #[test]
    fn validate_ip_accepts_v4_and_v6() {
        validate_ip("127.0.0.1").unwrap();
        validate_ip("::1").unwrap();
    }

    #[test]
    fn validate_ip_rejects_cidr_form() {
        assert!(validate_ip("10.0.0.0/8").is_err());
    }

    #[test]
    fn validate_cidr_accepts_v4_and_v6() {
        validate_cidr("10.0.0.0/8").unwrap();
        validate_cidr("2001:db8::/32").unwrap();
    }

    #[test]
    fn validate_cidr_rejects_bad_prefix() {
        assert!(validate_cidr("10.0.0.0/33").is_err());
        assert!(validate_cidr("2001:db8::/129").is_err());
        assert!(validate_cidr("10.0.0.0").is_err());
    }

    #[test]
    fn validate_entry_dispatches_by_kind() {
        validate_entry(RuleKind::Domain, "proxy.local").unwrap();
        validate_entry(RuleKind::Ip, "192.168.1.1").unwrap();
        validate_entry(RuleKind::Cidr, "192.168.0.0/16").unwrap();
    }

    #[test]
    fn validate_whitelist_rejects_invalid_domain() {
        let entries = vec![WhitelistEntry::new("bad domain", RuleKind::Domain)];
        let error = validate_whitelist(&entries).unwrap_err();
        assert_eq!(error.code, "validation.domain_invalid");
        assert_eq!(
            error.debug_context.as_deref(),
            Some(entries[0].id.to_string().as_str())
        );
    }

    #[test]
    fn validate_bypass_rejects_duplicate() {
        let first = BypassEntry::new("10.0.0.0/8", RuleKind::Cidr);
        let second = BypassEntry::new("10.0.0.0/8", RuleKind::Cidr);
        let entries = vec![first, second.clone()];
        let error = validate_bypass(&entries).unwrap_err();
        assert_eq!(error.code, "validation.duplicate_rule");
        assert_eq!(
            error.debug_context.as_deref(),
            Some(second.id.to_string().as_str())
        );
    }

    #[test]
    fn validate_whitelist_entry_checks_value() {
        let entry = WhitelistEntry::new("bad domain", RuleKind::Domain);
        assert!(validate_whitelist_entry(&entry).is_err());
    }

    #[test]
    fn validate_bypass_ignores_disabled_entries_for_duplicates() {
        let mut disabled = BypassEntry::new("10.0.0.0/8", RuleKind::Cidr);
        disabled.enabled = false;
        let enabled = BypassEntry::new("10.0.0.0/8", RuleKind::Cidr);
        validate_bypass(&[disabled, enabled]).unwrap();
    }

    #[test]
    fn validate_whitelist_skips_disabled_invalid_entries() {
        let mut entry = WhitelistEntry::new("", RuleKind::Domain);
        entry.enabled = false;
        validate_whitelist(&[entry]).unwrap();
    }
}
