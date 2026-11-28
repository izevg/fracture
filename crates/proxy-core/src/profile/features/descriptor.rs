//! Profile descriptor construction and display-name sanitising.

use super::*;

/// Extracts a human-readable profile name from a VLESS URL fragment or host fallback.
///
/// Never returns UUIDs, `pbk`, `sid`, or other secret query parameters.
pub fn display_name_from_vless_url(link: &str) -> String {
    if let Ok(parsed) = url::Url::parse(link) {
        if let Some(fragment) = parsed.fragment() {
            let decoded = percent_decode(fragment);
            let sanitized = sanitize_display_name(&decoded);
            if !sanitized.is_empty() {
                return sanitized;
            }
            return String::new();
        }

        if let Some(host) = parsed.host_str() {
            let sanitized = sanitize_display_name(host);
            if !sanitized.is_empty() {
                return sanitized;
            }
        }
    }

    String::new()
}

/// Builds a redacted [`ProfileDescriptor`] from already-parsed VLESS link parameters.
#[allow(clippy::too_many_arguments)]
pub fn build_profile_descriptor_from_vless_params(
    tag: &str,
    link: &str,
    transport_type: &str,
    security: &str,
    flow: Option<&str>,
    xhttp_mode: Option<&str>,
    path: Option<&str>,
    sni: Option<&str>,
    host: Option<&str>,
    _fingerprint: Option<&str>,
) -> ProfileDescriptor {
    let transport = parse_transport(transport_type);
    let security_kind = parse_security(security);
    let supported = is_supported_vless(transport_type, security);
    let display_name = display_name_from_vless_url(link);

    let flow = flow.map(str::to_string);
    let xhttp_mode = xhttp_mode.map(str::to_string);
    let path = path.map(str::to_string);
    let sni = sni.map(sanitize_optional_field);
    let host = host.map(sanitize_optional_field);

    let mut warnings = Vec::new();
    if !supported {
        warnings.push(format!(
            "unsupported vless transport/security: type={transport_type}, security={security}"
        ));
    }

    let mut descriptor = ProfileDescriptor {
        tag: tag.to_string(),
        display_name,
        protocol: ProfileProtocol::Vless,
        transport,
        security: security_kind,
        flow,
        xhttp_mode,
        path,
        sni,
        host,
        features: Vec::new(),
        warnings,
        supported,
    };
    descriptor.features = profile_features_for_descriptor(&descriptor);
    descriptor
}

/// Computes profile-local features from transport, security, and flow fields.
pub fn profile_features_for_descriptor(desc: &ProfileDescriptor) -> Vec<ProfileFeature> {
    let mut features = Vec::new();

    if desc
        .flow
        .as_deref()
        .is_some_and(|flow| flow.contains("vision"))
    {
        features.push(ProfileFeature::FlowVision);
    }

    match desc.transport {
        ProfileTransport::Xhttp => features.push(ProfileFeature::TransportXhttp),
        ProfileTransport::Ws => features.push(ProfileFeature::TransportWs),
        ProfileTransport::Tcp => {}
    }

    match desc.security {
        ProfileSecurity::Reality => features.push(ProfileFeature::SecurityReality),
        ProfileSecurity::Tls => features.push(ProfileFeature::SecurityTls),
        ProfileSecurity::None => {}
    }

    features
}

fn is_supported_vless(transport_type: &str, security_raw: &str) -> bool {
    match transport_type {
        "tcp" => security_raw == "reality",
        "xhttp" | "ws" => matches!(security_raw, "none" | "" | "tls" | "reality"),
        _ => false,
    }
}

fn parse_transport(transport_type: &str) -> ProfileTransport {
    match transport_type {
        "xhttp" => ProfileTransport::Xhttp,
        "ws" => ProfileTransport::Ws,
        _ => ProfileTransport::Tcp,
    }
}

fn parse_security(security: &str) -> ProfileSecurity {
    match security {
        "reality" => ProfileSecurity::Reality,
        "tls" => ProfileSecurity::Tls,
        "none" | "" => ProfileSecurity::None,
        _ => ProfileSecurity::None,
    }
}

fn sanitize_display_name(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return String::new();
    }

    if is_uuid(trimmed) {
        return String::new();
    }

    if looks_like_secret_token(trimmed) {
        return String::new();
    }

    if contains_embedded_uuid(trimmed) || trimmed.contains("vless://") {
        return String::new();
    }

    trimmed.to_string()
}

fn contains_embedded_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() < 36 {
        return false;
    }

    for start in 0..=bytes.len() - 36 {
        let candidate = std::str::from_utf8(&bytes[start..start + 36]).ok();
        if candidate.is_some_and(is_uuid) {
            return true;
        }
    }

    false
}

fn sanitize_optional_field(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.is_empty() || looks_like_secret_token(trimmed) {
        return String::new();
    }
    trimmed.to_string()
}

fn is_uuid(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }
    bytes.iter().enumerate().all(|(index, byte)| {
        if [8, 13, 18, 23].contains(&index) {
            *byte == b'-'
        } else {
            byte.is_ascii_hexdigit()
        }
    })
}

fn looks_like_secret_token(value: &str) -> bool {
    if is_uuid(value) {
        return true;
    }
    let lower = value.to_ascii_lowercase();
    lower.contains("pbk=") || lower.contains("sid=") || lower.starts_with("pbk")
}

fn percent_decode(value: &str) -> String {
    let mut bytes = Vec::with_capacity(value.len());
    let raw = value.as_bytes();
    let mut index = 0;

    while index < raw.len() {
        match raw[index] {
            b'%' if index + 2 < raw.len() => {
                let hex = &raw[index + 1..index + 3];
                if let Ok(parsed) = u8::from_str_radix(std::str::from_utf8(hex).unwrap_or(""), 16) {
                    bytes.push(parsed);
                    index += 3;
                    continue;
                }
                bytes.push(b'%');
            }
            b'+' => bytes.push(b' '),
            byte => bytes.push(byte),
        }
        index += 1;
    }

    String::from_utf8_lossy(&bytes).into_owned()
}
