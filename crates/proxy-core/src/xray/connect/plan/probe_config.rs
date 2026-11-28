//! Probe-core xray config. canon.connect-carousel C5.
//!
//! A separate short-lived xray instance, never the session core: one
//! authenticated loopback SOCKS inbound per candidate, routed to its own
//! overlay-applied copy of the profile outbound. No tun, no metrics, no
//! observatory.
//!
//! DNS: no `dns` section and `domainStrategy: AsIs`, matching the desktop mixed
//! inbound (the OS resolver is not trapped by a tunnel there). The Android probe
//! core runs inside the VPN process, where the server hostname must be resolved
//! outside the tunnel; if it needs the tunnel DNS block, extend this builder with
//! an explicit parameter instead of forking it.

use serde_json::{json, Value};
use thiserror::Error;

use super::apply::apply_overlay;
use crate::consts::net::LOOPBACK_HOST;
use crate::error::{IpcErrorKind, ProxyError};
use crate::xray::connect::probe::Candidate;

/// Outbound tag prefix for probe outbounds. Must never match `PROXY_SELECTOR`.
pub const PROBE_OUTBOUND_PREFIX: &str = "probe-";
/// Inbound tag prefix for probe SOCKS inbounds.
pub const PROBE_INBOUND_PREFIX: &str = "probe-in-";
/// Tag prefix of the hidden fragment outbounds.
pub const PROBE_FRAG_PREFIX: &str = "frag-";

/// Tag of the probe outbound for candidate `index`.
#[must_use]
pub fn probe_outbound_tag(index: u8) -> String {
    format!("{PROBE_OUTBOUND_PREFIX}{index}")
}

/// Tag of the probe SOCKS inbound for candidate `index`.
#[must_use]
pub fn probe_inbound_tag(index: u8) -> String {
    format!("{PROBE_INBOUND_PREFIX}{index}")
}

/// Probe config builder failure.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ProbeConfigError {
    /// `first_port + candidate index` does not fit a TCP port.
    #[error("probe port range overflows u16: first_port {first_port}, candidate index {index}")]
    PortOverflow { first_port: u16, index: u8 },
}

impl From<ProbeConfigError> for ProxyError {
    fn from(error: ProbeConfigError) -> Self {
        ProxyError::with_debug(
            IpcErrorKind::InvalidInput,
            "connect.probe_port_range",
            "Probe port range is invalid",
            error.to_string(),
        )
    }
}

/// Loopback port of the probe SOCKS inbound for candidate `index`, or `None`
/// when it would exceed `u16::MAX`.
#[must_use]
pub fn probe_port(first_port: u16, index: u8) -> Option<u16> {
    first_port.checked_add(u16::from(index))
}

/// Builds the probe core config.
///
/// `profile_outbound` is one built `proxy-*` outbound (its tag is replaced).
/// Candidate `c` listens on `probe_port(first_port, c.index)`; the caller must
/// pick `first_port` so that the whole range is free, and passes the per-run
/// random `auth` (user, password) the runner will use. Errors with
/// [`ProbeConfigError::PortOverflow`] if any candidate port exceeds `u16::MAX`.
///
/// `bind_interface`: when `Some`, every `probe-*` and `frag-*` outbound gets
/// `streamSettings.sockopt.interface` so the probe egresses the physical NIC
/// (not a tunnel). An `interface` already set by the profile is kept. The
/// `direct` outbound is left alone.
pub fn build_probe_config(
    profile_outbound: &Value,
    candidates: &[Candidate],
    first_port: u16,
    auth: (&str, &str),
    bind_interface: Option<&str>,
) -> Result<Value, ProbeConfigError> {
    let (user, pass) = auth;
    let mut outbounds = Vec::new();
    let mut inbounds = Vec::new();
    let mut rules = Vec::new();

    for candidate in candidates {
        let out_tag = probe_outbound_tag(candidate.index);
        let in_tag = probe_inbound_tag(candidate.index);
        let frag_tag = format!("{PROBE_FRAG_PREFIX}{}", candidate.index);

        let port =
            probe_port(first_port, candidate.index).ok_or(ProbeConfigError::PortOverflow {
                first_port,
                index: candidate.index,
            })?;

        let mut outbound = profile_outbound.clone();
        outbound["tag"] = json!(out_tag);
        let mut frag = apply_overlay(&mut outbound, &candidate.overlay, &frag_tag);
        if let Some(interface) = bind_interface {
            bind_interface_if_absent(&mut outbound, interface);
            if let Some(frag) = frag.as_mut() {
                bind_interface_if_absent(frag, interface);
            }
        }
        outbounds.push(outbound);
        outbounds.extend(frag);

        inbounds.push(json!({
            "tag": in_tag,
            "listen": LOOPBACK_HOST,
            "port": port,
            "protocol": "socks",
            "settings": {
                "auth": "password",
                "accounts": [{ "user": user, "pass": pass }],
                "udp": false,
            },
        }));
        rules.push(json!({
            "type": "field",
            "inboundTag": [in_tag],
            "outboundTag": out_tag,
        }));
    }
    outbounds.push(json!({ "tag": "direct", "protocol": "freedom" }));

    Ok(json!({
        "log": { "loglevel": "warning" },
        "inbounds": inbounds,
        "outbounds": outbounds,
        "routing": { "domainStrategy": "AsIs", "rules": rules },
    }))
}

/// Sets `streamSettings.sockopt.interface` unless the outbound already has one.
fn bind_interface_if_absent(outbound: &mut Value, interface: &str) {
    let sockopt = &mut outbound["streamSettings"]["sockopt"];
    if let Some(map) = sockopt.as_object_mut() {
        map.entry("interface".to_string())
            .or_insert_with(|| json!(interface));
    } else {
        *sockopt = json!({ "interface": interface });
    }
}
