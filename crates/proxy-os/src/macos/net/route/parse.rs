//! Parsers for `route -n get`, `netstat -rn` and `networksetup -getdnsservers` output.

use std::net::IpAddr;

use crate::error::{OsProxyError, RouteErrorKind, RouteOperation};
use crate::route::{parse_ip_addr_loose, stderr_not_found, DefaultRouteCandidate, ExistingRoute};

pub fn parse_route_get(output: &str) -> Result<(Option<IpAddr>, Option<String>), OsProxyError> {
    let mut gateway = None;
    let mut interface = None;

    for line in output.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("gateway:") {
            let value = value.trim();
            if !value.is_empty() && !value.eq_ignore_ascii_case("default") {
                gateway = Some(parse_ip_addr_loose(value)?);
            }
        } else if let Some(value) = line.strip_prefix("interface:") {
            let value = value.trim();
            if !value.is_empty() {
                interface = Some(value.to_string());
            }
        }
    }

    Ok((gateway, interface))
}

/// Exact macOS `/sbin/route` output flag table from Apple `network_cmds/route.tproj/route.c`
/// (`routeflags` printed inside `flags: <...>`). Note that `RTF_DEAD` is omitted by `route.c`
/// while `PINNED`, `b016`, and `b024` are present verbatim.
const KNOWN_MACOS_ROUTE_FLAGS: &[&str] = &[
    "UP",
    "GATEWAY",
    "HOST",
    "REJECT",
    "DYNAMIC",
    "MODIFIED",
    "DONE",
    "DELCLONE",
    "CLONING",
    "XRESOLVE",
    "LLINFO",
    "STATIC",
    "BLACKHOLE",
    "b016",
    "PROTO2",
    "PROTO1",
    "PRCLONING",
    "WASCLONED",
    "PROTO3",
    "PINNED",
    "LOCAL",
    "BROADCAST",
    "MULTICAST",
    "IFSCOPE",
    "CONDEMNED",
    "IFREF",
    "PROXY",
    "ROUTER",
    "b024",
    "GLOBAL",
];

enum ParsedMask {
    Default,
    Addr(IpAddr),
}

enum ParsedGateway {
    Ip(IpAddr),
    Link,
}

impl ParsedGateway {
    fn ip(&self) -> Option<IpAddr> {
        match self {
            Self::Ip(addr) => Some(*addr),
            Self::Link => None,
        }
    }
}

#[derive(Default)]
struct ParsedRouteGet {
    destination: Option<IpAddr>,
    destination_is_default: bool,
    mask: Option<ParsedMask>,
    gateway: Option<ParsedGateway>,
    interface: Option<String>,
    flags_seen: bool,
    has_gateway_flag: bool,
    has_host_flag: bool,
    blackhole: bool,
}

impl ParsedRouteGet {
    fn apply_line(&mut self, line: &str, wanted: ipnet::IpNet) -> Result<(), OsProxyError> {
        let Some((key, raw_value)) = line.split_once(':') else {
            return Ok(());
        };
        let value = raw_value.trim();
        match key.trim() {
            "destination" => {
                self.destination_is_default = value.eq_ignore_ascii_case("default");
                self.destination = Some(parse_destination_value(value, wanted)?);
            }
            "mask" => self.mask = Some(parse_mask_value(value)?),
            "gateway" => self.gateway = Some(parse_gateway_value(value)?),
            "interface" => self.interface = (!value.is_empty()).then(|| value.to_string()),
            "flags" => self.apply_flags(value)?,
            _ => {}
        }
        Ok(())
    }

    fn apply_flags(&mut self, value: &str) -> Result<(), OsProxyError> {
        let Some(inner) = value.strip_prefix('<').and_then(|s| s.strip_suffix('>')) else {
            return Err(OsProxyError::route_kind(
                RouteOperation::Parse,
                RouteErrorKind::Parse,
                format!("malformed route flags {value}"),
            ));
        };
        for raw_token in inner.split(',') {
            let token = raw_token.trim();
            if !KNOWN_MACOS_ROUTE_FLAGS.contains(&token) {
                return Err(OsProxyError::route_kind(
                    RouteOperation::Parse,
                    RouteErrorKind::Parse,
                    format!("unknown route flag token in {value}"),
                ));
            }
            match token {
                "GATEWAY" => self.has_gateway_flag = true,
                "HOST" => self.has_host_flag = true,
                "BLACKHOLE" | "REJECT" => self.blackhole = true,
                _ => {}
            }
        }
        self.flags_seen = true;
        Ok(())
    }

    fn has_complete_identity(&self) -> bool {
        let direct_interface_route =
            self.interface.is_some() && self.flags_seen && !self.has_gateway_flag;
        self.blackhole
            || (self.interface.is_some() && self.gateway.is_some())
            || direct_interface_route
    }
}

fn parse_destination_value(value: &str, wanted: ipnet::IpNet) -> Result<IpAddr, OsProxyError> {
    if value.eq_ignore_ascii_case("default") {
        return Ok(match wanted {
            ipnet::IpNet::V4(_) => IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED),
            ipnet::IpNet::V6(_) => IpAddr::V6(std::net::Ipv6Addr::UNSPECIFIED),
        });
    }
    parse_ip_addr_loose(value)
}

fn parse_mask_value(value: &str) -> Result<ParsedMask, OsProxyError> {
    if value.eq_ignore_ascii_case("default") {
        return Ok(ParsedMask::Default);
    }
    value
        .parse::<IpAddr>()
        .map(ParsedMask::Addr)
        .map_err(|error| {
            OsProxyError::route_kind(
                RouteOperation::Parse,
                RouteErrorKind::Parse,
                format!("invalid route mask {value}: {error}"),
            )
        })
}

fn parse_gateway_value(value: &str) -> Result<ParsedGateway, OsProxyError> {
    if value.is_empty() {
        return Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            "empty route gateway",
        ));
    }
    // Interface-only routes on macOS report a numeric link-layer token (`link#<u32>`).
    if let Some(index) = value.strip_prefix("link#") {
        let valid_index = !index.is_empty()
            && index.bytes().all(|b| b.is_ascii_digit())
            && index.parse::<u32>().is_ok();
        if valid_index {
            return Ok(ParsedGateway::Link);
        }
        return Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("invalid link gateway {value}"),
        ));
    }
    parse_ip_addr_loose(value).map(ParsedGateway::Ip)
}

fn validate_route_identity(
    destination: IpAddr,
    parsed: &ParsedRouteGet,
    wanted: ipnet::IpNet,
) -> Result<(), OsProxyError> {
    if let Some(gateway) = parsed.gateway.as_ref().and_then(ParsedGateway::ip) {
        if gateway.is_ipv4() != destination.is_ipv4() {
            return Err(OsProxyError::route_kind(
                RouteOperation::Parse,
                RouteErrorKind::Parse,
                format!("route gateway {gateway} does not match destination family {destination}"),
            ));
        }
    }
    if parsed.has_gateway_flag && parsed.gateway.is_none() {
        return Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("indeterminate route get output for {wanted}: GATEWAY flag without gateway"),
        ));
    }
    // Every complete macOS `route -n get` record names a target: blackhole/reject flags,
    // an interface paired with a valid gateway/link token, or a direct `-interface` record
    // carrying an interface and valid flags without `GATEWAY`. Validate BEFORE prefix
    // comparison so truncated network lookups never masquerade as /32 or /128 misses.
    if !parsed.has_complete_identity() {
        return Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("indeterminate route get output for {wanted}: incomplete route identity"),
        ));
    }
    Ok(())
}

fn host_prefix_len(destination: IpAddr) -> u8 {
    match destination {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    }
}

fn resolve_prefix(
    destination: IpAddr,
    parsed: &ParsedRouteGet,
    wanted: ipnet::IpNet,
) -> Result<u8, OsProxyError> {
    match &parsed.mask {
        // Only default routes and explicit `HOST`-flagged routes omit `mask:`.
        None if parsed.destination_is_default => Ok(0),
        None if parsed.has_host_flag => Ok(host_prefix_len(destination)),
        None => Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("indeterminate route get output for {wanted}: missing mask for non-host route"),
        )),
        Some(ParsedMask::Default) => Ok(0),
        Some(ParsedMask::Addr(mask_ip)) if destination.is_ipv4() != mask_ip.is_ipv4() => {
            Err(OsProxyError::route_kind(
                RouteOperation::Parse,
                RouteErrorKind::Parse,
                format!("route mask {mask_ip} does not match destination family {destination}"),
            ))
        }
        Some(ParsedMask::Addr(mask_ip)) => mask_prefix_len(*mask_ip),
    }
}

/// Parses `route -n get` stdout and stderr into the route for exactly `wanted` (route get
/// does longest-prefix lookup, so a broader match such as `default` is NOT a hit).
/// On macOS, an absent split route exits 0 with empty stdout and `"not in table"` on stderr;
/// truly empty or malformed output returns `Err` so verification never confuses unreadable
/// output with proven absence or replacement ownership.
pub fn parse_route_get_exact_streams(
    stdout: &str,
    stderr: &str,
    wanted: ipnet::IpNet,
) -> Result<Option<ExistingRoute>, OsProxyError> {
    let mut parsed = ParsedRouteGet::default();
    for line in stdout.lines() {
        parsed.apply_line(line.trim(), wanted)?;
    }

    let Some(destination) = parsed.destination else {
        if stderr_not_found(stdout) || stderr_not_found(stderr) {
            return Ok(None);
        }
        return Err(OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("indeterminate route get output for {wanted}: missing destination"),
        ));
    };
    validate_route_identity(destination, &parsed, wanted)?;
    let prefix = resolve_prefix(destination, &parsed, wanted)?;
    if destination != wanted.addr() || prefix != wanted.prefix_len() {
        return Ok(None);
    }
    Ok(Some(ExistingRoute {
        gateway: parsed.gateway.as_ref().and_then(ParsedGateway::ip),
        interface: parsed.interface,
        blackhole: parsed.blackhole,
    }))
}

/// Convenience wrapper for single-stream `route -n get` parsing in tests.
#[cfg(test)]
pub fn parse_route_get_exact(
    output: &str,
    wanted: ipnet::IpNet,
) -> Result<Option<ExistingRoute>, OsProxyError> {
    parse_route_get_exact_streams(output, "", wanted)
}

fn mask_prefix_len(mask: IpAddr) -> Result<u8, OsProxyError> {
    let valid = match mask {
        IpAddr::V4(addr) => {
            let bits = u32::from(addr);
            let ones = bits.leading_ones();
            (ones == 32 || (bits << ones) == 0).then_some(ones as u8)
        }
        IpAddr::V6(addr) => {
            let bits = u128::from(addr);
            let ones = bits.leading_ones();
            (ones == 128 || (bits << ones) == 0).then_some(ones as u8)
        }
    };
    valid.ok_or_else(|| {
        OsProxyError::route_kind(
            RouteOperation::Parse,
            RouteErrorKind::Parse,
            format!("non-contiguous route mask {mask}"),
        )
    })
}

pub fn parse_netstat_defaults(output: &str) -> Vec<DefaultRouteCandidate> {
    let mut candidates = Vec::new();
    for line in output.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.first().copied() != Some("default") || cols.len() < 4 {
            continue;
        }
        // `netstat -rn` columns: Destination Gateway Flags Netif [Expire]. Reject (R)
        // and blackhole (B) defaults, or the `!` marker, are never an uplink.
        let flags = cols.get(2).copied().unwrap_or_default();
        if flags.contains(['R', 'B']) || cols[3..].contains(&"!") {
            continue;
        }
        // Prefer the unscoped default; an interface-scoped one (`I`) ranks after it.
        let metric = if flags.contains('I') { 10 } else { 0 };
        candidates.push(DefaultRouteCandidate {
            interface: cols[3].to_string(),
            gateway: parse_ip_addr_loose(cols[1]).ok(),
            metric,
        });
    }
    candidates
}

pub fn parse_dnsservers(output: &str) -> Vec<IpAddr> {
    if output.to_ascii_lowercase().contains("aren't any") {
        return Vec::new();
    }

    output
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.to_ascii_lowercase().contains("dns server"))
        .filter_map(|line| line.parse::<IpAddr>().ok())
        .collect()
}

/// Parses `/usr/sbin/networksetup -listnetworkserviceorder` and returns the first
/// enabled macOS Network Service bound to `device` (exact match).
pub fn parse_network_service_for_device(output: &str, device: &str) -> Option<String> {
    if device.is_empty() {
        return None;
    }

    let mut current_service: Option<String> = None;
    for raw_line in output.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            current_service = None;
            continue;
        }
        if let Some(service_name) = parse_enabled_service_header(line) {
            current_service = Some(service_name);
            continue;
        }
        if line.starts_with("(*)") {
            current_service = None;
            continue;
        }
        if let Some(service) = current_service.take() {
            if extract_device_name(line).is_some_and(|found| found == device) {
                return Some(service);
            }
        }
    }
    None
}

fn parse_enabled_service_header(line: &str) -> Option<String> {
    let rest = line.strip_prefix('(')?;
    let (index, name) = rest.split_once(')')?;
    if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let name = name.trim();
    (!name.is_empty()).then(|| name.to_string())
}

fn extract_device_name(line: &str) -> Option<&str> {
    let (_, tail) = line.split_once("Device:")?;
    let device = tail.split([',', ')']).next()?.trim();
    (!device.is_empty()).then_some(device)
}
