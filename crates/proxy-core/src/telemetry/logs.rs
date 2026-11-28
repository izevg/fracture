//! Shared log event DTOs and secret redaction for desktop and mobile log streams.

use serde::{Deserialize, Serialize};

/// Severity of a log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum LogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

/// Origin of a log event.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub enum LogSource {
    Service,
    Xray,
    Vpn,
    System,
}

/// One sanitized log event with a monotonic cursor id.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LogEvent {
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub id: u64,
    #[cfg_attr(feature = "ts", ts(type = "number"))]
    pub timestamp_ms: i64,
    pub level: LogLevel,
    pub source: LogSource,
    pub message: String,
}

/// Monotonic cursor used for log tail pagination.
pub type LogCursor = u64;

/// Request to tail recent log events from a ring buffer or file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LogTailRequest {
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub after_id: Option<LogCursor>,
    #[serde(default = "default_tail_limit")]
    pub limit: u32,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sources: Option<Vec<LogSource>>,
    #[serde(default)]
    #[serde(skip_serializing_if = "Option::is_none")]
    pub levels: Option<Vec<LogLevel>>,
}

fn default_tail_limit() -> u32 {
    500
}

impl Default for LogTailRequest {
    fn default() -> Self {
        Self {
            after_id: None,
            limit: 500,
            sources: None,
            levels: None,
        }
    }
}

/// Page of log events and the next cursor for pagination.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
pub struct LogTailResponse {
    pub events: Vec<LogEvent>,
    #[cfg_attr(feature = "ts", ts(type = "number | null"))]
    pub next_cursor: Option<LogCursor>,
}

/// Masks subscription secrets, proxy URLs, and UUID tokens in log text.
pub fn redact_log_message(message: &str) -> String {
    let mut result = redact_proxy_urls(message);
    result = redact_subscription_urls(&result);
    result = redact_paths(&result);
    result = redact_uuids(&result);
    result
}

/// Infers severity from common tracing/xray log prefixes.
pub fn infer_log_level(line: &str) -> LogLevel {
    let trimmed = line.trim_start();
    let upper = trimmed.to_ascii_uppercase();

    if upper.starts_with("[ERROR]")
        || upper.starts_with("ERROR:")
        || upper.contains("[ERROR]")
        || upper.contains(" LEVEL=ERROR")
    {
        return LogLevel::Error;
    }
    if upper.starts_with("[WARN]")
        || upper.starts_with("[WARNING]")
        || upper.starts_with("WARN:")
        || upper.contains("[WARN]")
        || upper.contains("[WARNING]")
        || upper.contains(" LEVEL=WARN")
    {
        return LogLevel::Warn;
    }
    if upper.starts_with("[DEBUG]")
        || upper.starts_with("DEBUG:")
        || upper.contains("[DEBUG]")
        || upper.contains(" LEVEL=DEBUG")
    {
        return LogLevel::Debug;
    }
    if upper.starts_with("[INFO]")
        || upper.starts_with("INFO:")
        || upper.contains("[INFO]")
        || upper.contains(" LEVEL=INFO")
    {
        return LogLevel::Info;
    }

    LogLevel::Info
}

fn redact_proxy_urls(message: &str) -> String {
    let mut result = String::with_capacity(message.len());
    let mut rest = message;

    while let Some(start) = rest.find("vless://").or_else(|| rest.find("vmess://")) {
        let scheme_end = rest[start..]
            .find("://")
            .map(|offset| start + offset + 3)
            .unwrap_or(start);
        result.push_str(&rest[..start]);
        result.push_str(&rest[start..scheme_end]);

        let after_scheme = &rest[scheme_end..];
        let end = after_scheme
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']')
            .unwrap_or(after_scheme.len());
        let url = &after_scheme[..end];

        if rest[start..].starts_with("vless://") {
            result.push_str(&redact_vless_url(url));
        } else {
            result.push_str(&redact_vmess_url(url));
        }

        rest = &after_scheme[end..];
    }

    result.push_str(rest);
    result
}

fn redact_vless_url(url: &str) -> String {
    if let Some(at) = url.find('@') {
        let userinfo = &url[..at];
        let rest = &url[at..];
        format!("{}{}", redact_token(userinfo), rest)
    } else {
        redact_token(url)
    }
}

fn redact_vmess_url(url: &str) -> String {
    if url.len() <= 12 {
        return "<redacted>".to_string();
    }
    format!(
        "vmess://{}…{}",
        &url[8..12],
        &url[url.len().saturating_sub(4)..]
    )
}

fn redact_subscription_urls(message: &str) -> String {
    let mut result = String::with_capacity(message.len());
    let mut rest = message;

    while let Some(http_idx) = rest.find("http://").or_else(|| rest.find("https://")) {
        result.push_str(&rest[..http_idx]);
        let after_scheme = &rest[http_idx..];
        let end = after_scheme
            .find(|c: char| c.is_whitespace() || c == '"' || c == '\'' || c == ')' || c == ']')
            .unwrap_or(after_scheme.len());
        let url = &after_scheme[..end];

        if url.contains('?') {
            result.push_str(&redact_http_subscription_url(url));
        } else {
            result.push_str(url);
        }

        rest = &after_scheme[end..];
    }

    result.push_str(rest);
    result
}

fn redact_http_subscription_url(url: &str) -> String {
    let (base, query) = match url.split_once('?') {
        Some(parts) => parts,
        None => return redact_host(url),
    };

    if query.len() <= 8 {
        return format!("{base}?<redacted>");
    }

    let redacted_query = redact_token(query);
    if let Some(host_start) = base.find("://") {
        let host_and_path = &base[host_start + 3..];
        if let Some(slash) = host_and_path.find('/') {
            let host = &host_and_path[..slash];
            let path = &host_and_path[slash..];
            return format!(
                "{}://{}{}?{}",
                &base[..host_start],
                redact_host(host),
                path,
                redacted_query
            );
        }
        return format!(
            "{}://{}?{}",
            &base[..host_start],
            redact_host(host_and_path),
            redacted_query
        );
    }

    format!("{base}?{redacted_query}")
}

fn redact_uuids(message: &str) -> String {
    let mut result = String::with_capacity(message.len());
    let mut rest = message;

    while let Some((offset, uuid)) = find_uuid_token_with_offset(rest) {
        result.push_str(&rest[..offset]);
        result.push_str(&redact_token(uuid));
        rest = &rest[offset + uuid.len()..];
    }

    result.push_str(rest);
    result
}

fn redact_paths(message: &str) -> String {
    let mut result = String::with_capacity(message.len());
    let mut token = String::new();

    for ch in message.chars() {
        if is_path_delimiter(ch) {
            result.push_str(&redact_path_token(&token));
            token.clear();
            result.push(ch);
        } else {
            token.push(ch);
        }
    }
    result.push_str(&redact_path_token(&token));

    result
}

fn is_path_delimiter(ch: char) -> bool {
    ch.is_whitespace() || matches!(ch, '"' | '\'' | ',' | ';')
}

fn redact_path_token(token: &str) -> String {
    if token.is_empty() {
        return String::new();
    }

    let mut start = 0usize;
    let mut end: usize;
    let chars: Vec<char> = token.chars().collect();
    end = chars.len();

    while start < chars.len() && matches!(chars[start], '(' | '[' | '{') {
        start += 1;
    }
    while end > start && matches!(chars[end - 1], ')' | ']' | '}' | '.' | ':') {
        end -= 1;
    }

    if start >= end {
        return token.to_string();
    }

    let prefix: String = chars[..start].iter().collect();
    let core: String = chars[start..end].iter().collect();
    let suffix: String = chars[end..].iter().collect();

    if !looks_like_path(&core) {
        return token.to_string();
    }

    format!("{prefix}{}{suffix}", redact_path_core(&core))
}

fn looks_like_path(token: &str) -> bool {
    if token.contains("://") {
        return false;
    }

    if token.starts_with("~/") || token.starts_with('/') || token.starts_with("\\\\") {
        return true;
    }

    let bytes = token.as_bytes();
    bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/')
}

fn redact_path_core(token: &str) -> String {
    let normalized = token.replace('\\', "/");
    let components: Vec<&str> = normalized
        .split('/')
        .filter(|part| !part.is_empty())
        .collect();
    let tail = components.last().copied().unwrap_or("path");
    let tail = if tail.len() > 12 {
        redact_token(tail)
    } else {
        tail.to_string()
    };

    if token.starts_with("~/") {
        return format!("~/…/{tail}");
    }
    if token.starts_with('/') {
        return format!("/…/{tail}");
    }
    if token.starts_with("\\\\") {
        return format!("\\\\…\\{tail}");
    }

    let bytes = token.as_bytes();
    if bytes.len() >= 3 && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        let drive = &token[..2];
        return format!("{drive}/…/{tail}");
    }

    format!("…/{tail}")
}

fn find_uuid_token_with_offset(slice: &str) -> Option<(usize, &str)> {
    if slice.len() < 36 {
        return None;
    }

    let bytes = slice.as_bytes();
    for offset in 0..=slice.len().saturating_sub(36) {
        if !slice.is_char_boundary(offset) || !slice.is_char_boundary(offset + 36) {
            continue;
        }
        let candidate = &slice[offset..offset + 36];
        if !is_uuid_pattern(candidate) {
            continue;
        }
        let before_ok = offset == 0 || !is_hex_byte(bytes[offset - 1]);
        let after_ok = offset + 36 >= bytes.len() || !is_hex_byte(bytes[offset + 36]);
        if before_ok && after_ok {
            return Some((offset, candidate));
        }
    }

    None
}

fn is_uuid_pattern(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 36 {
        return false;
    }

    for (index, &byte) in bytes.iter().enumerate() {
        match index {
            8 | 13 | 18 | 23 => {
                if byte != b'-' {
                    return false;
                }
            }
            _ => {
                if !is_hex_byte(byte) {
                    return false;
                }
            }
        }
    }

    true
}

fn is_hex_byte(byte: u8) -> bool {
    byte.is_ascii_hexdigit()
}

fn redact_host(value: &str) -> String {
    if value.is_empty() || value.len() <= 6 {
        return "<redacted>".to_string();
    }
    format!("{}…{}", &value[..3], &value[value.len() - 3..])
}

fn redact_token(value: &str) -> String {
    if value.len() <= 8 {
        return "<redacted>".to_string();
    }
    format!("{}…{}", &value[..4], &value[value.len() - 4..])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_vless_url_masks_uuid() {
        let input = "connecting vless://11111111-1111-1111-1111-111111111111@entry.example.com:443?type=xhttp";
        let redacted = redact_log_message(input);
        assert!(!redacted.contains("11111111-1111-1111-1111-111111111111"));
        assert!(redacted.contains("entry"));
        assert!(redacted.contains('…'));
    }

    #[test]
    fn redact_subscription_url_masks_query_token() {
        let input = "fetch https://cdn.example.com/sub/team-alpha?token=super-secret-subscription-token-value&format=plain";
        let redacted = redact_log_message(input);
        assert!(!redacted.contains("super-secret-subscription-token-value"));
        assert!(redacted.contains("cdn…pha") || redacted.contains("…"));
    }

    #[test]
    fn redact_short_subscription_url_masks_query_token() {
        let input = "fetch https://cdn.example.com/sub?token=secret123";
        let redacted = redact_log_message(input);
        assert!(!redacted.contains("secret123"));
    }

    #[test]
    fn redact_standalone_uuid() {
        let input = "user id aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee in config";
        let redacted = redact_log_message(input);
        assert!(!redacted.contains("aaaaaaaa-bbbb-cccc-dddd-eeeeeeeeeeee"));
        assert!(redacted.contains('…') || redacted.contains("<redacted>"));
    }

    #[test]
    fn redact_unix_path() {
        let input = "open /Users/ivan/.config/fracture/secret-token.json failed";
        let redacted = redact_log_message(input);
        assert!(!redacted.contains("/Users/ivan/.config/fracture/secret-token.json"));
        assert!(redacted.contains("/…/"));
    }

    #[test]
    fn redact_windows_path() {
        let input = r"load C:\Users\ivan\AppData\Roaming\Fracture\settings.json";
        let redacted = redact_log_message(input);
        assert!(!redacted.contains(r"C:\Users\ivan\AppData\Roaming\Fracture\settings.json"));
        assert!(redacted.contains("C:/…/"));
    }

    #[test]
    fn infer_log_level_from_bracket_prefixes() {
        assert_eq!(infer_log_level("[INFO] service ready"), LogLevel::Info);
        assert_eq!(infer_log_level("[WARN] retrying"), LogLevel::Warn);
        assert_eq!(infer_log_level("[ERROR] failed"), LogLevel::Error);
        assert_eq!(infer_log_level("[DEBUG] trace"), LogLevel::Debug);
    }

    #[test]
    fn infer_log_level_from_xray_style() {
        assert_eq!(
            infer_log_level("2024/01/02 03:04:05 [Warning] something"),
            LogLevel::Warn
        );
        assert_eq!(
            infer_log_level("2024/01/02 03:04:05 [Error] dial failed"),
            LogLevel::Error
        );
    }

    #[test]
    fn log_tail_request_defaults_limit_to_500() {
        let request: LogTailRequest = serde_json::from_str("{}").unwrap();
        assert_eq!(request.limit, 500);
        assert!(request.after_id.is_none());
    }
}
