//! VK OAuth implicit-flow URLs and redirect fragment/query capture.
//!
//! Matches the desktop/mobile OAuth flow used by VK Calls clients: the user signs
//! in inside an embedded WebView and VK redirects to `oauth.vk.ru/blank.html` with
//! `#access_token=...&expires_in=...&user_id=...`.

use std::fmt;

use url::{form_urlencoded, Url};
use zeroize::Zeroizing;

/// Authorization URL with a same-origin redirect on `oauth.vk.ru`.
pub const VK_DESKTOP_AUTH_URL: &str = "https://oauth.vk.ru/authorize?\
client_id=7793118&\
scope=1073737727&\
redirect_uri=https://oauth.vk.ru/blank.html&\
display=page&\
response_type=token&\
revoke=1&\
v=5.199";

/// Mobile authorization uses the same endpoint in the external browser and WebView.
pub const VK_MOBILE_AUTH_URL: &str = VK_DESKTOP_AUTH_URL;

/// Interactive sign-in before requesting a token from a mobile WebView.
pub const VK_MOBILE_LOGIN_URL: &str = "https://m.vk.ru/";

/// Redirect path that carries the implicit-flow token fragment.
pub const VK_BLANK_REDIRECT_PATH: &str = "/blank.html";

/// Parsed OAuth redirect capture from a VK WebView navigation URL.
pub struct OAuthCapture {
    pub host: String,
    pub path: String,
    pub access_token: Option<Zeroizing<String>>,
    pub user_id: Option<String>,
    pub expires_in_secs: Option<u64>,
    pub error: Option<String>,
    pub is_silent_token: bool,
}

impl fmt::Debug for OAuthCapture {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthCapture")
            .field("host", &self.host)
            .field("path", &self.path)
            .field("has_access_token", &self.access_token.is_some())
            .field("user_id", &self.user_id)
            .field("expires_in_secs", &self.expires_in_secs)
            .field("error", &self.error)
            .field("is_silent_token", &self.is_silent_token)
            .finish()
    }
}

impl OAuthCapture {
    pub fn has_token(&self) -> bool {
        self.access_token
            .as_ref()
            .is_some_and(|token| !token.is_empty())
    }
}

/// Returns true if `host` belongs to `vk.com` or `vk.ru`.
pub fn is_vk_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    lower == "vk.com" || lower.ends_with(".vk.com") || lower == "vk.ru" || lower.ends_with(".vk.ru")
}

/// Parses an OAuth redirect URL from a WebView (`#fragment` takes precedence over `?query`).
///
/// Returns `None` when the URL is not on a VK host or contains no OAuth parameters.
pub fn parse_oauth_redirect(raw: &str) -> Option<OAuthCapture> {
    let trimmed = unwrap_js_string(raw);
    let url = Url::parse(&trimmed).ok()?;
    let host = url.host_str()?;
    if !is_vk_host(host) {
        return None;
    }

    let mut access_token: Option<Zeroizing<String>> = None;
    let mut user_id: Option<String> = None;
    let mut expires_in_secs: Option<u64> = None;
    let mut error: Option<String> = None;
    let mut is_silent_token = false;
    let mut saw_any_param = false;

    for part in [url.query(), url.fragment()].into_iter().flatten() {
        if part.is_empty() {
            continue;
        }
        if part.to_ascii_lowercase().contains("silent_token") {
            is_silent_token = true;
        }
        for (key, value) in form_urlencoded::parse(part.as_bytes()) {
            saw_any_param = true;
            let val = value.trim();
            match key.as_ref() {
                "access_token" if !val.is_empty() => {
                    access_token = Some(Zeroizing::new(val.to_owned()));
                }
                "user_id" if !val.is_empty() => {
                    user_id = Some(val.to_owned());
                }
                "expires_in" if !val.is_empty() => {
                    if let Ok(secs) = val.parse::<u64>() {
                        expires_in_secs = Some(secs);
                    }
                }
                "error" | "error_code" if !val.is_empty() => {
                    error = Some(val.to_owned());
                }
                "silent_token" => {
                    is_silent_token = true;
                }
                "type" if val.eq_ignore_ascii_case("silent_token") => {
                    is_silent_token = true;
                }
                _ => {}
            }
        }
    }

    if !saw_any_param {
        return None;
    }

    Some(OAuthCapture {
        host: host.to_owned(),
        path: url.path().to_owned(),
        access_token,
        user_id,
        expires_in_secs,
        error,
        is_silent_token,
    })
}

fn unwrap_js_string(raw: &str) -> String {
    let mut value = raw.trim();
    if value.len() >= 2 {
        let bytes = value.as_bytes();
        if (bytes[0] == b'"' && bytes[bytes.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[bytes.len() - 1] == b'\'')
        {
            value = &value[1..value.len() - 1];
        }
    }
    value.replace("\\\"", "\"").replace("\\/", "/")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mobile_authorization_uses_the_same_origin_for_the_callback() {
        let auth = Url::parse(VK_MOBILE_AUTH_URL).expect("valid mobile authorization URL");
        assert_eq!(auth.scheme(), "https");
        assert_eq!(auth.host_str(), Some("oauth.vk.ru"));
        assert_eq!(auth.path(), "/authorize");
        let params: std::collections::HashMap<_, _> = auth.query_pairs().collect();
        assert_eq!(
            params.get("redirect_uri").map(|value| value.as_ref()),
            Some("https://oauth.vk.ru/blank.html")
        );
        assert_eq!(
            params.get("display").map(|value| value.as_ref()),
            Some("page")
        );
    }

    #[test]
    fn mobile_login_starts_at_the_interactive_site() {
        assert_eq!(VK_MOBILE_LOGIN_URL, "https://m.vk.ru/");
    }

    #[test]
    fn parses_fragment_token_on_blank_html() {
        let url = "https://oauth.vk.ru/blank.html#access_token=vk1.a.secret_fixture&expires_in=86400&user_id=123456";
        let capture = parse_oauth_redirect(url).expect("should parse VK redirect");
        assert!(capture.has_token());
        assert_eq!(
            capture.access_token.as_deref().map(String::as_str),
            Some("vk1.a.secret_fixture")
        );
        assert_eq!(capture.user_id.as_deref(), Some("123456"));
        assert_eq!(capture.expires_in_secs, Some(86400));
        assert!(capture.error.is_none());
        assert!(!capture.is_silent_token);
    }

    #[test]
    fn fragment_overrides_query_params() {
        let url = "https://oauth.vk.com/blank.html?access_token=old#access_token=fresh&user_id=42";
        let capture = parse_oauth_redirect(url).expect("should parse");
        assert_eq!(
            capture.access_token.as_deref().map(String::as_str),
            Some("fresh")
        );
        assert_eq!(capture.user_id.as_deref(), Some("42"));
    }

    #[test]
    fn detects_error_and_silent_token() {
        let err_url =
            "https://oauth.vk.ru/blank.html#error=access_denied&error_description=User+denied";
        let capture = parse_oauth_redirect(err_url).expect("should parse error");
        assert!(!capture.has_token());
        assert_eq!(capture.error.as_deref(), Some("access_denied"));

        let silent_url =
            "https://id.vk.ru/blank.html?payload=%7B%22type%22%3A%22silent_token%22%7D";
        let silent = parse_oauth_redirect(silent_url).expect("should parse silent");
        assert!(silent.is_silent_token);
        assert!(!silent.has_token());
    }

    #[test]
    fn rejects_non_vk_hosts_and_empty_params() {
        assert!(parse_oauth_redirect("https://evil.example/blank.html#access_token=abc").is_none());
        assert!(parse_oauth_redirect("https://notvk.ru/blank.html#access_token=abc").is_none());
        assert!(parse_oauth_redirect("https://oauth.vk.ru/blank.html").is_none());
    }

    #[test]
    fn debug_redacts_access_token() {
        let url = "https://oauth.vk.ru/blank.html#access_token=super_secret_token&user_id=99";
        let capture = parse_oauth_redirect(url).expect("should parse");
        let rendered = format!("{capture:?}");
        assert!(!rendered.contains("super_secret_token"));
        assert!(rendered.contains("has_access_token: true"));
    }
}
