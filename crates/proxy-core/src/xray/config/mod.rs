//! Xray JSON config generation from subscription links and routing rules.

use serde_json::{json, Value};
use uuid::Uuid;

use crate::config::mobile::XraySessionSpec;
use crate::config::rules::{BypassEntry, RuleKind, WhitelistEntry};
use crate::consts::net::{
    LOOPBACK_HOST, METRICS_INBOUND_TAG, METRICS_PORT_OFFSET, MIXED_INBOUND_TAG, TUNNEL_INBOUND_TAG,
};
use crate::error::{IpcErrorKind, ProxyError};
use crate::profile::features::{
    aggregate_subscription_capabilities, ProfileDescriptor, SubscriptionCapabilities,
};
use crate::protocol::subscription_body::ServerAuto;
use crate::protocol::vless::{parsed_vless_profile_from_link, VlessKind, PROXY_SELECTOR};
use crate::xray::connect::{apply_overlay, profile_identity, OverlayTarget};
use crate::xray::tuning::{apply_transport_tuning, TransportTuningProfile};

mod inbounds;
mod routing;
#[cfg(test)]
mod tests;

use inbounds::{bind_outbounds_to_interface, bootstrap_hostnames, build_inbounds_json, tunnel_dns};
use routing::{append_server_auto_profile, build_routing_rules, ProxyRoute, PROXY_BALANCER_TAG};

/// Which inbound shape the generated runtime config should use.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum XrayInboundProfile {
    /// Desktop: local mixed HTTP/SOCKS on `127.0.0.1` (system proxy adapters).
    #[default]
    DesktopMixed,
    /// Android foundation: TUN inbound for VPNService fd handoff (experimental).
    AndroidTun,
    /// Desktop system tunnel: native xray `tun` inbound (privileged service)
    /// plus the mixed inbound so probes and metrics keep working. Outbounds are
    /// bound to the physical interface via `sockopt.interface` to avoid loops.
    DesktopTun {
        /// OS tun device name (`utunN`, `Fracture`, `fracture0`).
        name: String,
        mtu: u16,
        /// Whether IPv6 is carried through the tunnel (affects DNS strategy).
        ipv6: bool,
    },
}

impl XrayInboundProfile {
    pub fn inbound_tag(&self) -> &'static str {
        match self {
            XrayInboundProfile::DesktopMixed => MIXED_INBOUND_TAG,
            XrayInboundProfile::AndroidTun | XrayInboundProfile::DesktopTun { .. } => {
                TUNNEL_INBOUND_TAG
            }
        }
    }

    fn is_tunnel(&self) -> bool {
        !matches!(self, XrayInboundProfile::DesktopMixed)
    }
}

/// Local network CIDR ranges routed direct (matches Python generator).
pub const LOCAL_CIDRS: &[&str] = &[
    "10.0.0.0/8",
    "10.10.0.0/16",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.168.0.0/16",
    "::1/128",
    "fc00::/7",
    "fe80::/10",
];

/// Fake inbound tag for Xray built-in DNS client traffic (`dns.tag`).
/// Must be routed to `direct` on tun profiles (Android and desktop) so proxy-host bootstrap DNS never
/// loops through the proxy that cannot dial until DNS succeeds.
pub const TUNNEL_DNS_INTERNAL_TAG: &str = "dns-internal";

/// Outbound that answers TUN-captured port-53 queries via the built-in DNS module.
pub const TUNNEL_DNS_OUT_TAG: &str = "dns-out";

/// TUN MTU written into the Android inbound JSON and `XraySessionSpec.mtu`.
pub const ANDROID_TUN_MTU: u16 = 9000;

/// Public resolvers embedded in the tun DNS module (Android and desktop); Android also
/// advertises them to the OS via `XraySessionSpec.dns_servers`.
pub const TUNNEL_DNS_SERVERS: &[&str] = &["1.1.1.1", "8.8.8.8"];

/// IPv4 address assigned to the Android TUN (VpnService.Builder.addAddress).
pub const ANDROID_TUN_ADDRESS_V4: &str = "10.8.0.2";

/// IPv6 address assigned to the Android TUN when IPv6 is enabled.
pub const ANDROID_TUN_ADDRESS_V6: &str = "fd00::2";

/// Input for building a full Xray runtime config.
pub struct XrayBuildInput<'a> {
    pub port: u16,
    pub links: Vec<String>,
    pub whitelist: &'a [WhitelistEntry],
    pub bypass: &'a [BypassEntry],
    pub inbound_profile: XrayInboundProfile,
    pub transport_tuning: crate::xray::tuning::TransportTuningConfig,
    pub selected_profile_tag: Option<&'a str>,
    /// Physical interface every outbound binds to (`sockopt.interface`).
    /// Required for [`XrayInboundProfile::DesktopTun`], ignored otherwise.
    pub bind_interface: Option<&'a str>,
    /// Carousel overlay bound to one profile; only the `proxy-*` outbound with that
    /// identity is modified (canon.connect-carousel C2, amend1 R2).
    /// Ignored when `transport_tuning.profile` is not `Off` (user intent wins, C8).
    pub connect_overlay: Option<OverlayTarget<'a>>,
}

/// Result of a successful Xray config build.
#[derive(Debug)]
pub struct XrayBuildResult {
    pub config: Value,
    pub profile_count: u32,
    pub skipped_errors: Vec<String>,
    pub capabilities: SubscriptionCapabilities,
}

/// Largest inbound port that still fits `inbound + METRICS_PORT_OFFSET` in `u16`.
pub const MAX_INBOUND_PORT_FOR_METRICS: u16 = u16::MAX - METRICS_PORT_OFFSET;

/// Local HTTP listen port for Xray metrics (`/debug/vars`), offset from inbound port.
///
/// Rejects `0` and inbound ports above [`MAX_INBOUND_PORT_FOR_METRICS`] (`65434`)
/// so the metrics port cannot wrap.
pub fn metrics_listen_port(inbound_port: u16) -> Result<u16, ProxyError> {
    if inbound_port == 0 || inbound_port > MAX_INBOUND_PORT_FOR_METRICS {
        return Err(ProxyError::new(
            IpcErrorKind::InvalidInput,
            "validation.metrics_port",
            format!(
                "Inbound port {inbound_port} is out of range (1..={MAX_INBOUND_PORT_FOR_METRICS})"
            ),
        ));
    }
    Ok(inbound_port + METRICS_PORT_OFFSET)
}

/// Builds an Xray config matching the Python `build_config()` structure.
pub fn build_xray_config(input: &XrayBuildInput<'_>) -> Result<XrayBuildResult, ProxyError> {
    build_xray_config_with_server_auto(input, None)
}

/// Whether the selection denotes the synthetic 3x-ui Auto profile.
pub fn is_server_auto_profile_tag(tag: &str) -> bool {
    tag == PROXY_BALANCER_TAG
}

impl XrayBuildResult {
    pub fn server_auto_profile_tag(&self) -> Option<&str> {
        self.capabilities
            .profiles
            .iter()
            .find(|p| p.supported && is_server_auto_profile_tag(&p.tag))
            .map(|p| p.tag.as_str())
    }
}

pub fn build_xray_config_with_server_auto(
    input: &XrayBuildInput<'_>,
    server_auto: Option<&ServerAuto>,
) -> Result<XrayBuildResult, ProxyError> {
    let mut counters = [0u32; 3];
    let mut unsupported_counter = 0u32;
    let mut outbounds = Vec::new();
    let mut descriptors = Vec::new();
    let mut skipped_errors = Vec::new();

    for (index, link) in input.links.iter().enumerate() {
        let link_index = index + 1;
        match parsed_vless_profile_from_link(link, "") {
            Ok(parsed) => {
                if parsed.descriptor.supported {
                    match finalize_supported_outbound(parsed, &mut counters) {
                        Ok((outbound, descriptor)) => {
                            descriptors.push(descriptor);
                            outbounds.push(outbound);
                        }
                        Err(error) => {
                            let detail = error
                                .debug_context
                                .as_deref()
                                .unwrap_or(error.user_message.as_str());
                            skipped_errors.push(format!("#{link_index}: {detail}"));
                        }
                    }
                } else {
                    unsupported_counter += 1;
                    let tag = format!("{PROXY_SELECTOR}unsupported-{unsupported_counter}");
                    let mut descriptor = parsed.descriptor;
                    descriptor.tag = tag;
                    let warning = descriptor
                        .warnings
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "unsupported vless profile".to_string());
                    descriptors.push(descriptor);
                    skipped_errors.push(format!("#{link_index}: {warning}"));
                }
            }
            Err(error) => {
                let detail = error
                    .debug_context
                    .as_deref()
                    .unwrap_or(error.user_message.as_str());
                skipped_errors.push(format!("#{link_index}: {detail}"));
            }
        }
    }

    let server_fallback = server_auto.and_then(|auto| {
        if outbounds.len() == input.links.len() {
            outbounds
                .get(auto.fallback_index)?
                .get("tag")?
                .as_str()
                .map(str::to_owned)
        } else {
            None
        }
    });
    if let Some(fallback) = &server_fallback {
        append_server_auto_profile(&mut descriptors, fallback);
    }
    let capabilities = aggregate_subscription_capabilities(descriptors, skipped_errors.clone());

    if outbounds.is_empty() {
        let debug_context = if skipped_errors.is_empty() {
            None
        } else {
            Some(skipped_errors.join("; "))
        };
        return Err(ProxyError {
            kind: crate::IpcErrorKind::Subscription,
            code: "subscription.no_profiles".to_string(),
            user_message: "Subscription does not contain supported VLESS links".to_string(),
            debug_context,
            capabilities: Some(Box::new(capabilities)),
        });
    }

    let profile_count = capabilities.supported_profile_count;
    let preferred_tag = preferred_outbound_tag(input.selected_profile_tag, &outbounds);
    let tunnel = input.inbound_profile.is_tunnel();
    let bind_interface = match (&input.inbound_profile, input.bind_interface) {
        (XrayInboundProfile::DesktopTun { .. }, None) => {
            return Err(ProxyError::new(
                IpcErrorKind::InvalidInput,
                "validation.bind_interface_required",
                "DesktopTun requires the physical interface name to bind outbounds to",
            ));
        }
        (XrayInboundProfile::DesktopTun { .. }, Some(name)) if name.trim().is_empty() => {
            return Err(ProxyError::new(
                IpcErrorKind::InvalidInput,
                "validation.bind_interface_required",
                "DesktopTun bind interface must not be empty",
            ));
        }
        (XrayInboundProfile::DesktopTun { .. }, Some(name)) => Some(name),
        _ => None,
    };
    let pinned = input.selected_profile_tag == Some(preferred_tag.as_str());
    let use_balancer = outbounds.len() > 1 && !pinned;
    let route = if use_balancer {
        ProxyRoute::Balancer(PROXY_BALANCER_TAG)
    } else {
        ProxyRoute::Outbound(&preferred_tag)
    };
    let routing_rules =
        build_routing_rules(input.whitelist, input.bypass, &input.inbound_profile, route);

    let mut all_outbounds = outbounds;
    all_outbounds.push(json!({ "tag": "direct", "protocol": "freedom" }));
    all_outbounds.push(json!({ "tag": "block", "protocol": "blackhole" }));
    if tunnel {
        // Built-in DNS outbound: TUN port-53 → dns-out → dns-internal (tcp → proxy, bootstrap → direct).
        all_outbounds.push(json!({ "tag": TUNNEL_DNS_OUT_TAG, "protocol": "dns" }));
    }

    // The carousel supplements the profile; a user-chosen tuning profile wins (C8).
    if input.transport_tuning.profile == TransportTuningProfile::Off {
        if let Some(target) = input.connect_overlay {
            apply_connect_overlay(&mut all_outbounds, target);
        }
    }
    apply_transport_tuning(&mut all_outbounds, &input.transport_tuning)?;
    if let Some(interface) = bind_interface {
        bind_outbounds_to_interface(&mut all_outbounds, interface);
    }

    let bootstrap = bootstrap_hostnames(&all_outbounds);
    let metrics_port = metrics_listen_port(input.port)?;
    // Tun: IPIfNonMatch resolves via the built-in DNS module, whose remote lookups go
    // through the proxy (tcp://) and whose proxy-host bootstrap goes direct.
    // Desktop mixed inbound keeps AsIs — no TUN DNS loop.
    let domain_strategy = if tunnel { "IPIfNonMatch" } else { "AsIs" };

    let mut config = json!({
        "log": { "loglevel": "info" },
        "stats": {},
        "policy": {
            "system": {
                "statsInboundUplink": true,
                "statsInboundDownlink": true,
                "statsOutboundUplink": true,
                "statsOutboundDownlink": true,
            },
        },
        "metrics": {
            "tag": METRICS_INBOUND_TAG,
            "listen": format!("{LOOPBACK_HOST}:{metrics_port}"),
        },
        "inbounds": build_inbounds_json(input.port, &input.inbound_profile),
        "outbounds": all_outbounds,
        "burstObservatory": {
            "subjectSelector": [PROXY_SELECTOR],
            "pingConfig": {
                "destination": "https://connectivitycheck.gstatic.com/generate_204",
                "connectivity": "https://www.apple.com/library/test/success.html",
                "interval": "30s",
                "sampling": 3,
                "timeout": "5s",
                "httpMethod": "HEAD",
            },
        },
        "routing": {
            "domainStrategy": domain_strategy,
            "rules": routing_rules,
        },
    });

    if use_balancer {
        if let Some((auto, fallback)) = server_auto.zip(server_fallback) {
            config["routing"]["balancers"] = json!([{
                "tag": PROXY_BALANCER_TAG,
                "selector": [PROXY_SELECTOR],
                "fallbackTag": fallback,
                "strategy": { "type": "leastPing" },
            }]);
            auto.apply_probe(&mut config);
        } else {
            config["routing"]["balancers"] = json!([proxy_balancer(&preferred_tag)]);
        }
    }

    if let Some(dns) = tunnel_dns(&input.inbound_profile, &bootstrap) {
        config
            .as_object_mut()
            .expect("config object")
            .insert("dns".to_string(), dns);
    }

    Ok(XrayBuildResult {
        config,
        profile_count,
        skipped_errors,
        capabilities,
    })
}

/// Tag of the hidden ClientHello-fragment outbound shared by every proxy outbound.
pub const CONNECT_FRAG_TAG: &str = "frag-0";

/// Applies the carousel overlay to the `proxy-*` outbound whose profile identity
/// matches `target` (others stay byte-identical) and appends the hidden fragment
/// outbound once if it took effect.
fn apply_connect_overlay(outbounds: &mut Vec<Value>, target: OverlayTarget<'_>) {
    let mut frag = None;
    for outbound in outbounds.iter_mut().filter(|o| is_proxy_tag(o)) {
        if profile_identity(outbound).as_ref() == Some(target.identity) {
            frag = apply_overlay(outbound, target.overlay, CONNECT_FRAG_TAG).or(frag);
        }
    }
    outbounds.extend(frag);
}

pub(crate) fn is_proxy_tag(outbound: &Value) -> bool {
    outbound
        .get("tag")
        .and_then(Value::as_str)
        .is_some_and(|tag| tag.starts_with(PROXY_SELECTOR))
}

/// leastLoad balancer over every `proxy-*` outbound.
///
/// No `baselines`: XHTTP+REALITY observatory RTT is ~0.7-1.1 s, so a 500 ms
/// baseline would disqualify healthy links. `maxRTT` leaves headroom above that.
fn proxy_balancer(fallback_tag: &str) -> Value {
    json!({
        "tag": PROXY_BALANCER_TAG,
        "selector": [PROXY_SELECTOR],
        "fallbackTag": fallback_tag,
        "strategy": {
            "type": "leastLoad",
            "settings": {
                "expected": 1,
                "maxRTT": "3s",
                "costs": [
                    { "regexp": true, "match": "^proxy-reality-", "value": 0.0 },
                    { "regexp": true, "match": "^proxy-xhttp-", "value": 1000.0 },
                    { "regexp": true, "match": "^proxy-ws-", "value": 2000.0 },
                ],
            },
        },
    })
}

/// Builds an Android session spec from the same constants embedded in the JSON.
///
/// Forces [`XrayInboundProfile::AndroidTun`] so MTU / DNS / inbound tag cannot
/// drift from a desktop mixed inbound.
#[allow(clippy::result_large_err)] // same `ProxyError` as `build_xray_config`
pub fn build_android_session_spec(
    input: &XrayBuildInput<'_>,
) -> Result<XraySessionSpec, ProxyError> {
    build_android_session_spec_with_server_auto(input, None)
}

/// Builds an Android session using the optional Auto policy from a 3x-ui subscription.
#[allow(clippy::result_large_err)] // same `ProxyError` as `build_xray_config`
pub fn build_android_session_spec_with_server_auto(
    input: &XrayBuildInput<'_>,
    server_auto: Option<&ServerAuto>,
) -> Result<XraySessionSpec, ProxyError> {
    let android_input = XrayBuildInput {
        port: input.port,
        links: input.links.clone(),
        whitelist: input.whitelist,
        bypass: input.bypass,
        inbound_profile: XrayInboundProfile::AndroidTun,
        transport_tuning: input.transport_tuning.clone(),
        selected_profile_tag: input.selected_profile_tag,
        bind_interface: None,
        connect_overlay: input.connect_overlay,
    };
    let mut result = build_xray_config_with_server_auto(&android_input, server_auto)?;
    // libXray runs in-process on Android and xray's `metrics` app does
    // `expvar.Publish("stats")`, which panics ("Reuse of exported var name") on any
    // second `core.New` in the same process (preflight, reconnect, unclean stop).
    // Go cannot unpublish expvars, so the Android config never carries `metrics`;
    // the Android sampler uses OS counters only (no loopback metrics endpoint).
    strip_metrics_app(&mut result.config);
    let inbound_tag = XrayInboundProfile::AndroidTun.inbound_tag().to_string();
    let log_level = result
        .config
        .get("log")
        .and_then(|log| log.get("loglevel"))
        .and_then(Value::as_str)
        .unwrap_or("info")
        .to_string();
    let active_outbound =
        resolve_android_active_outbound(&result.config, input.selected_profile_tag);
    let preflight_config_json =
        serde_json::to_string(&validation_view(&result.config)).map_err(|error| {
            ProxyError::with_debug(
                IpcErrorKind::Internal,
                "xray.config_serialize",
                "Failed to serialize Android Xray preflight config",
                error.to_string(),
            )
        })?;
    let config_json = serde_json::to_string(&result.config).map_err(|error| {
        ProxyError::with_debug(
            IpcErrorKind::Internal,
            "xray.config_serialize",
            "Failed to serialize Android Xray config",
            error.to_string(),
        )
    })?;

    Ok(XraySessionSpec {
        config_json,
        preflight_config_json,
        inbound_tag,
        mtu: ANDROID_TUN_MTU,
        dns_servers: TUNNEL_DNS_SERVERS
            .iter()
            .map(|server| (*server).to_string())
            .collect(),
        tun_address_v4: ANDROID_TUN_ADDRESS_V4.to_string(),
        tun_address_v6: Some(ANDROID_TUN_ADDRESS_V6.to_string()),
        log_level,
        session_id: Uuid::new_v4().to_string(),
        active_outbound,
        relay_egress_targets: Vec::new(),
        relay_egress_budget: None,
    })
}

fn strip_metrics_app(config: &mut Value) {
    if let Some(object) = config.as_object_mut() {
        object.remove("metrics");
        // Without the metrics endpoint, burstObservatory results cannot be read on
        // Android. Keep it only when a routing balancer needs observatory decisions.
        let has_balancers = object
            .get("routing")
            .and_then(|routing| routing.get("balancers"))
            .and_then(Value::as_array)
            .is_some_and(|balancers| !balancers.is_empty());
        if !has_balancers {
            object.remove("burstObservatory");
        }
    }
}

fn resolve_android_active_outbound(config: &Value, selected_tag: Option<&str>) -> Option<String> {
    if let Some(tag) = selected_tag {
        let matches_proxy = config
            .get("outbounds")
            .and_then(Value::as_array)
            .is_some_and(|outbounds| {
                outbounds.iter().any(|outbound| {
                    outbound.get("tag").and_then(Value::as_str) == Some(tag)
                        && !matches!(
                            outbound.get("protocol").and_then(Value::as_str),
                            Some("freedom" | "blackhole" | "dns")
                        )
                })
            });
        if matches_proxy {
            return Some(tag.to_string());
        }
    }
    first_proxy_outbound_tag(config)
}

/// Config safe to hand to `xray run -test`: tun inbounds removed.
///
/// `xray run -test` instantiates the core, and the tun handler creates the utun
/// device at construction time. On a host where the live core already owns the
/// device that fails the test (and on any host it mutates network state), so a
/// tun config is never validated as-is.
pub fn validation_view(config: &Value) -> Value {
    let mut config = config.clone();
    if let Some(inbounds) = config.get_mut("inbounds").and_then(Value::as_array_mut) {
        inbounds.retain(|inbound| inbound.get("protocol").and_then(Value::as_str) != Some("tun"));
    }
    config
}

/// True when any inbound is a tun inbound.
pub fn has_tun_inbound(config: &Value) -> bool {
    config
        .get("inbounds")
        .and_then(Value::as_array)
        .is_some_and(|inbounds| {
            inbounds
                .iter()
                .any(|inbound| inbound.get("protocol").and_then(Value::as_str) == Some("tun"))
        })
}

/// Tag of the first non-utility outbound (not `freedom` / `blackhole` / `dns`).
pub fn first_proxy_outbound_tag(config: &Value) -> Option<String> {
    config
        .get("outbounds")?
        .as_array()?
        .iter()
        .find_map(|outbound| {
            let tag = outbound
                .get("tag")?
                .as_str()
                .filter(|tag| !tag.is_empty())?;
            let protocol = outbound
                .get("protocol")
                .and_then(Value::as_str)
                .unwrap_or_default();
            (!matches!(protocol, "freedom" | "blackhole" | "dns")).then(|| tag.to_string())
        })
}

#[cfg_attr(not(test), allow(dead_code))]
fn build_proxy_outbound(
    link: &str,
    counters: &mut [u32; 3],
) -> Result<(Value, ProfileDescriptor), ProxyError> {
    let parsed = parsed_vless_profile_from_link(link, "")?;
    finalize_supported_outbound(parsed, counters)
}

fn finalize_supported_outbound(
    parsed: crate::protocol::vless::ParsedVlessProfile,
    counters: &mut [u32; 3],
) -> Result<(Value, ProfileDescriptor), ProxyError> {
    if !parsed.descriptor.supported {
        let detail = parsed
            .descriptor
            .warnings
            .first()
            .cloned()
            .unwrap_or_else(|| "unsupported vless profile".to_string());
        return Err(crate::error::ProxyError::with_debug(
            crate::error::IpcErrorKind::InvalidInput,
            "subscription.link_invalid",
            "Invalid VLESS subscription link",
            detail,
        ));
    }

    let index = kind_index(parsed.kind);
    counters[index] += 1;
    let tag = format!(
        "{PROXY_SELECTOR}{kind}-{count}",
        kind = parsed.kind.as_str(),
        count = counters[index]
    );

    let mut outbound = parsed.outbound;
    outbound["tag"] = json!(tag);
    let mut descriptor = parsed.descriptor;
    descriptor.tag = tag;
    Ok((outbound, descriptor))
}

fn kind_index(kind: VlessKind) -> usize {
    match kind {
        VlessKind::Reality => 0,
        VlessKind::Xhttp => 1,
        VlessKind::Ws => 2,
    }
}

fn preferred_outbound_tag(selected: Option<&str>, outbounds: &[Value]) -> String {
    if let Some(tag) = selected {
        if outbounds.iter().any(|outbound| {
            outbound
                .get("tag")
                .and_then(Value::as_str)
                .is_some_and(|outbound_tag| outbound_tag == tag)
        }) {
            return tag.to_string();
        }
    }

    outbounds
        .iter()
        .find_map(|outbound| {
            outbound
                .get("tag")
                .and_then(Value::as_str)
                .filter(|tag| tag.starts_with(&format!("{PROXY_SELECTOR}reality-")))
                .map(str::to_string)
        })
        .or_else(|| {
            outbounds
                .first()
                .and_then(|outbound| outbound.get("tag"))
                .and_then(Value::as_str)
                .map(str::to_string)
        })
        .unwrap_or_else(|| format!("{PROXY_SELECTOR}reality-1"))
}
