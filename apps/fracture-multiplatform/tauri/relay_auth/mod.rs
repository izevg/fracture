//! Tauri commands for relay authorization, token storage, and channel checks.

#[cfg(desktop)]
mod desktop;
#[cfg(any(mobile, test))]
pub(crate) mod mobile;

use proxy_core::{VkAuthStatus, VkTurnTestResult};
use relay_auth::parse_oauth_redirect;
use zeroize::Zeroizing;

pub(crate) struct ParsedManualVkAuth {
    pub(crate) access_token: Zeroizing<String>,
    pub(crate) user_id: Option<String>,
    pub(crate) expires_in_secs: Option<u64>,
}

pub(crate) fn parse_manual_vk_redirect(input: &str) -> Result<ParsedManualVkAuth, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Вставьте ссылку из адресной строки после авторизации".to_string());
    }
    let normalized = if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
        trimmed.to_owned()
    } else if trimmed.starts_with('#') || trimmed.starts_with('?') {
        format!("https://oauth.vk.ru/blank.html{trimmed}")
    } else if trimmed.contains("access_token=") {
        format!("https://oauth.vk.ru/blank.html#{trimmed}")
    } else if trimmed.strip_prefix("vk1.").is_some_and(|token| {
        !token.is_empty()
            && token
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
    }) {
        return Ok(ParsedManualVkAuth {
            access_token: Zeroizing::new(trimmed.to_owned()),
            user_id: None,
            expires_in_secs: None,
        });
    } else {
        return Err(
            "Вставьте полный адрес из адресной строки браузера после авторизации".to_string(),
        );
    };
    let capture = parse_oauth_redirect(&normalized)
        .ok_or_else(|| "Ссылка не содержит параметров авторизации".to_string())?;
    if let Some(token) = capture.access_token {
        return Ok(ParsedManualVkAuth {
            access_token: token,
            user_id: capture.user_id,
            expires_in_secs: capture.expires_in_secs,
        });
    }
    if capture.error.is_some() {
        return Err("Авторизация отклонена".to_string());
    }
    Err("В вставленной ссылке не найден access_token — скопируйте всю адресную строку страницы blank.html".to_string())
}

#[cfg(mobile)]
pub(crate) use mobile::{finish_vk_call_best_effort, upgrade_mobile_vk_binding_if_needed};

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) async fn upgrade_mobile_vk_binding_if_needed(
    _app: &tauri::AppHandle,
    binding: &proxy_core::relay::BindingV1,
) -> Result<
    (
        proxy_core::relay::BindingV1,
        Option<relay_auth::ActiveVkCall>,
    ),
    String,
> {
    Ok((binding.clone(), None))
}

#[cfg(not(mobile))]
#[allow(dead_code)]
pub(crate) async fn finish_vk_call_best_effort(_call: relay_auth::ActiveVkCall) {}

#[tauri::command]
pub async fn get_vk_auth_status(app: tauri::AppHandle) -> Result<VkAuthStatus, String> {
    #[cfg(desktop)]
    {
        desktop::get_vk_auth_status(&app).await
    }
    #[cfg(mobile)]
    {
        mobile::get_vk_auth_status(&app).await
    }
}

#[tauri::command]
pub async fn start_vk_login(app: tauri::AppHandle) -> Result<VkAuthStatus, String> {
    #[cfg(desktop)]
    {
        desktop::start_vk_login(&app).await
    }
    #[cfg(mobile)]
    {
        mobile::start_vk_login(&app).await
    }
}

#[tauri::command]
pub async fn logout_vk(app: tauri::AppHandle) -> Result<VkAuthStatus, String> {
    #[cfg(desktop)]
    {
        desktop::logout_vk(&app).await
    }
    #[cfg(mobile)]
    {
        mobile::logout_vk(&app).await
    }
}

#[tauri::command]
pub async fn test_vk_turn_credentials(app: tauri::AppHandle) -> Result<VkTurnTestResult, String> {
    #[cfg(desktop)]
    {
        desktop::test_vk_turn_credentials(&app).await
    }
    #[cfg(mobile)]
    {
        mobile::test_vk_turn_credentials(&app).await
    }
}

#[tauri::command]
pub async fn open_vk_auth_in_browser() -> Result<String, String> {
    #[cfg(desktop)]
    {
        desktop::open_vk_auth_in_browser()
    }
    #[cfg(mobile)]
    {
        Ok(relay_auth::VK_MOBILE_AUTH_URL.to_owned())
    }
}

#[tauri::command]
pub async fn complete_vk_login_from_url(
    app: tauri::AppHandle,
    redirect_url: String,
) -> Result<VkAuthStatus, String> {
    #[cfg(desktop)]
    {
        desktop::complete_vk_login_from_url(&app, &redirect_url).await
    }
    #[cfg(mobile)]
    {
        mobile::complete_vk_login_from_url(&app, &redirect_url).await
    }
}

#[cfg(test)]
mod tests {
    use super::parse_manual_vk_redirect;

    #[test]
    fn parses_full_blank_html_url_and_raw_fragment() {
        let full = parse_manual_vk_redirect(
            "https://oauth.vk.ru/blank.html#access_token=vk1.a.demo&expires_in=86400&user_id=42",
        )
        .expect("full url");
        assert_eq!(full.access_token.as_str(), "vk1.a.demo");
        assert_eq!(full.user_id.as_deref(), Some("42"));
        assert_eq!(full.expires_in_secs, Some(86_400));

        let raw = parse_manual_vk_redirect("access_token=vk1.a.frag&user_id=7").expect("fragment");
        assert_eq!(raw.access_token.as_str(), "vk1.a.frag");
        assert_eq!(raw.user_id.as_deref(), Some("7"));
    }

    #[test]
    fn rejects_empty_or_non_vk_input() {
        assert!(parse_manual_vk_redirect("").is_err());
        assert!(parse_manual_vk_redirect("https://example.com/#access_token=abc").is_err());
    }

    #[test]
    fn accepts_vk_access_token_sent_from_the_pairing_page() {
        let parsed = parse_manual_vk_redirect(" vk1.a.demo ").expect("raw access token");
        assert_eq!(parsed.access_token.as_str(), "vk1.a.demo");
        assert_eq!(parsed.user_id, None);
        assert_eq!(parsed.expires_in_secs, None);
    }
}
