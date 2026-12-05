use reqwest::Url;
use tauri::AppHandle;

#[tauri::command]
pub async fn open_external_url(app: AppHandle, url: String) -> Result<(), String> {
    let url = parse_https_url(&url)?;
    open_platform_url(app, url).await
}

fn parse_https_url(input: &str) -> Result<Url, String> {
    let invalid = || "Expected an https:// URL without credentials".to_owned();
    let authority = input
        .strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .filter(|authority| !authority.is_empty() && !authority.contains('@'));
    if authority.is_none()
        || input
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || c == '\\')
    {
        return Err(invalid());
    }
    let url = Url::parse(input).map_err(|_| invalid())?;
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err(invalid());
    }
    Ok(url)
}

#[cfg(desktop)]
async fn open_platform_url(_: AppHandle, url: Url) -> Result<(), String> {
    tokio::task::spawn_blocking(move || open::that(url.as_str()))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("Could not open URL: {error}"))
}

#[cfg(target_os = "android")]
async fn open_platform_url(app: AppHandle, url: Url) -> Result<(), String> {
    crate::android::update::open_releases(&app, url.as_str())
        .await
        .map_err(|_| "Could not open URL on Android".to_owned())
}

#[cfg(target_os = "ios")]
async fn open_platform_url(_: AppHandle, _: Url) -> Result<(), String> {
    Err("Opening external URLs is unavailable on this platform".to_owned())
}

#[cfg(test)]
mod tests {
    use super::parse_https_url;

    #[test]
    fn external_urls_require_explicit_https_without_userinfo() {
        assert!(parse_https_url("https://example.com/path?q=foo%20bar").is_ok());
        for url in [
            "http://example.com",
            "https:example.com",
            "https:///example.com",
            "https://@example.com",
            "https://user:password@example.com",
            "https://example.com\\@other.com",
            "https://example.com\n",
            "file:///tmp/foo",
        ] {
            assert!(parse_https_url(url).is_err(), "{url}");
        }
    }
}
