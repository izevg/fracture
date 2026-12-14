//! Authenticated VK Calls TURN credential issuer.
//!
//! Protocol sequence (account-authenticated, no anonymous call links):
//! 1. `POST https://api.vk.ru/method/messages.getCallToken?v=5.285&client_id=6287487`
//! 2. `POST <ok_api>/fb.do` `method=auth.anonymLogin` (with `auth_token: call_token`)
//! 3. `POST <ok_api>/fb.do` `method=system.getInfo`
//! 4. `POST <ok_api>/fb.do` `method=vchat.startConversation`
//! 5. Fresh `open_account_session` + `POST <ok_api>/fb.do` `method=vchat.getConversationParams`
//! 6. Parse `turn_server` (`urls`, `username`, `credential`) -> `IssuedVkTurnCredentials`
//! 7. On cleanup: `vchat.hangupConversation` + `calls.forceFinish`

use std::{collections::HashSet, fmt, future::Future, net::Ipv6Addr, pin::Pin, time::Duration};

use proxy_core::relay::VkTurnCredentials;
use reqwest::{redirect::Policy, Client};
use serde_json::Value;
use url::Url;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::VkAuthError;

const VK_API_VERSION: &str = "5.285";
const VK_APP_ID: u64 = 6287487;
const OK_APPLICATION_KEY: &str = "CGMMEJLGDIHBABABA";
const DEFAULT_OK_API: &str = "https://calls.okcdn.ru/fb.do";
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const DEFAULT_TURN_TTL_SECS: i64 = 3600;
const ABANDON_FINISH_TIMEOUT: Duration = Duration::from_secs(6);
const CHROME_USER_AGENT: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) \
AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// TURN credentials returned by VK Calls `vchat.getConversationParams`.
#[derive(Clone)]
pub struct IssuedVkTurnCredentials {
    username: Zeroizing<String>,
    password: Zeroizing<String>,
    /// Raw TURN URIs (`turn:...` / `turns:...`) in server order.
    uris: Vec<String>,
    /// Unique UDP `host:port` endpoints in server order, with the primary first.
    host_ports: Vec<String>,
    ttl_secs: i64,
}

impl fmt::Debug for IssuedVkTurnCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("IssuedVkTurnCredentials")
            .field("server_count", &self.host_ports.len())
            .field("ttl_secs", &self.ttl_secs)
            .finish_non_exhaustive()
    }
}

impl IssuedVkTurnCredentials {
    pub fn primary_address(&self) -> &str {
        &self.host_ports[0]
    }

    pub fn host_ports(&self) -> &[String] {
        &self.host_ports
    }

    pub fn uris(&self) -> &[String] {
        &self.uris
    }

    pub fn server_count(&self) -> usize {
        self.host_ports.len()
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    pub fn password(&self) -> &str {
        &self.password
    }

    pub fn ttl_secs(&self) -> i64 {
        self.ttl_secs
    }

    /// Converts into `proxy_core::relay::VkTurnCredentials` for wire-2 `ExplicitTURN`.
    pub fn to_relay_credentials(&self, now_unix: i64) -> VkTurnCredentials {
        VkTurnCredentials {
            address: self.primary_address().to_owned(),
            extra_addresses: self.host_ports[1..].to_vec(),
            username: self.username.as_str().to_owned(),
            password: self.password.as_str().to_owned(),
            expires_at: now_unix.saturating_add(self.ttl_secs),
        }
    }
}

/// Handle to a VK Calls room started by the authenticated user.
///
/// Call [`ActiveVkCall::finish`] when the relay session ends to hang up the creator
/// session and finish the call cleanly.
pub struct ActiveVkCall {
    api_url: String,
    creator_session_key: Zeroizing<String>,
    access_token: Zeroizing<String>,
    conversation_id: String,
}

impl fmt::Debug for ActiveVkCall {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ActiveVkCall")
            .field("api_url", &self.api_url)
            .finish_non_exhaustive()
    }
}

impl ActiveVkCall {
    /// Best-effort cleanup: hangs up the creator on OK Calls and finishes the VK call.
    pub async fn finish(self, client: &VkCallsClient) {
        finish_call_with(client, &self).await;
    }
}

trait CallsTransport: Clone + Send + Sync + 'static {
    fn post_vk_form<'a>(
        &'a self,
        url: &'a str,
        fields: &'a [(&'a str, &'a str)],
        stage: &'static str,
    ) -> Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send + 'a>>;

    fn post_ok_form<'a>(
        &'a self,
        api_url: &'a str,
        fields: &'a [(&'a str, &'a str)],
        stage: &'static str,
    ) -> Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send + 'a>>;
}

impl CallsTransport for VkCallsClient {
    fn post_vk_form<'a>(
        &'a self,
        url: &'a str,
        fields: &'a [(&'a str, &'a str)],
        stage: &'static str,
    ) -> Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send + 'a>> {
        Box::pin(VkCallsClient::post_vk_form(self, url, fields, stage))
    }

    fn post_ok_form<'a>(
        &'a self,
        api_url: &'a str,
        fields: &'a [(&'a str, &'a str)],
        stage: &'static str,
    ) -> Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send + 'a>> {
        Box::pin(VkCallsClient::post_ok_form(self, api_url, fields, stage))
    }
}

async fn finish_call_with<T: CallsTransport>(transport: &T, call: &ActiveVkCall) {
    let _ = hangup_with(
        transport,
        &call.api_url,
        &call.creator_session_key,
        &call.conversation_id,
    )
    .await;
    let _ = force_finish_call_with(transport, &call.access_token, &call.conversation_id).await;
}

fn spawn_finish_best_effort_with<T: CallsTransport>(transport: T, call: ActiveVkCall) {
    spawn_bounded_cleanup(ABANDON_FINISH_TIMEOUT, async move {
        finish_call_with(&transport, &call).await;
    });
}

async fn start_and_acquire_turn_with<T: CallsTransport>(
    transport: &T,
    access_token: &str,
) -> Result<(IssuedVkTurnCredentials, ActiveVkCall), VkAuthError> {
    let token = access_token.trim();
    if token.is_empty() {
        return Err(VkAuthError::MissingToken);
    }

    let creator_device_id = Uuid::new_v4().to_string();
    let creator = open_account_session_with(transport, token, &creator_device_id).await?;

    verify_system_info_with(transport, &creator).await?;

    let conversation_id = Uuid::new_v4().to_string();
    let active_call = ActiveVkCall {
        api_url: creator.api_url.clone(),
        creator_session_key: creator.session_key.clone(),
        access_token: Zeroizing::new(token.to_owned()),
        conversation_id: conversation_id.clone(),
    };

    let cleanup_transport = transport.clone();
    acquire_with_cancellation_guard(
        active_call,
        async {
            start_conversation_with(transport, &creator, &conversation_id).await?;
            let worker_device_id = Uuid::new_v4().to_string();
            let worker_session =
                open_account_session_with(transport, token, &worker_device_id).await?;
            let params =
                get_conversation_params_with(transport, &worker_session, &conversation_id).await?;
            parse_turn_credentials(&params)
        },
        move |call| spawn_finish_best_effort_with(cleanup_transport, call),
    )
    .await
}

async fn open_account_session_with<T: CallsTransport>(
    transport: &T,
    access_token: &str,
    device_id: &str,
) -> Result<ApiSession, VkAuthError> {
    let token_url = format!(
        "https://api.vk.ru/method/messages.getCallToken?v={VK_API_VERSION}&client_id={VK_APP_ID}"
    );
    let token_json = transport
        .post_vk_form(
            &token_url,
            &[("env", "production"), ("access_token", access_token)],
            "messages.getCallToken",
        )
        .await?;

    let response = token_json
        .get("response")
        .ok_or(VkAuthError::InvalidResponse {
            detail: "missing_response",
        })?;
    let call_token = Zeroizing::new(
        response
            .get("token")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(VkAuthError::InvalidResponse {
                detail: "missing_call_token",
            })?
            .to_owned(),
    );
    let raw_api_url = response
        .get("api_base_url")
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_OK_API);
    let api_url = normalize_ok_api_url(raw_api_url)?;

    let session_data = Zeroizing::new(
        serde_json::json!({
            "auth_token": call_token.as_str(),
            "version": 3,
            "device_id": device_id,
            "client_version": "1.0.1"
        })
        .to_string(),
    );
    let login_json = transport
        .post_ok_form(
            &api_url,
            &[
                ("session_data", session_data.as_str()),
                ("device_id", device_id),
                ("verification_supported", "true"),
                ("verification_supported_v", "1"),
                ("client", "test"),
                ("gen_token", "true"),
                ("method", "auth.anonymLogin"),
                ("format", "JSON"),
                ("application_key", OK_APPLICATION_KEY),
            ],
            "auth.anonymLogin",
        )
        .await?;

    let session_key = Zeroizing::new(
        login_json
            .get("session_key")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .ok_or(VkAuthError::InvalidResponse {
                detail: "missing_session_key",
            })?
            .to_owned(),
    );

    Ok(ApiSession {
        api_url,
        session_key,
    })
}

async fn verify_system_info_with<T: CallsTransport>(
    transport: &T,
    session: &ApiSession,
) -> Result<(), VkAuthError> {
    let info = transport
        .post_ok_form(
            &session.api_url,
            &[
                ("method", "system.getInfo"),
                ("format", "JSON"),
                ("application_key", OK_APPLICATION_KEY),
                ("session_key", session.session_key.as_str()),
            ],
            "system.getInfo",
        )
        .await?;
    if info.get("serverTime").is_none() {
        return Err(VkAuthError::InvalidResponse {
            detail: "missing_server_time",
        });
    }
    Ok(())
}

async fn start_conversation_with<T: CallsTransport>(
    transport: &T,
    session: &ApiSession,
    conversation_id: &str,
) -> Result<(), VkAuthError> {
    let payload = serde_json::json!({
        "is_video": true,
        "with_join_link": true,
        "join_by_link": true,
        "community_user_id": 0,
        "caller_app_id": VK_APP_ID
    })
    .to_string();

    let _ = transport
        .post_ok_form(
            &session.api_url,
            &[
                ("conversationId", conversation_id),
                ("isVideo", "true"),
                ("protocolVersion", "6"),
                ("createJoinLink", "true"),
                ("payload", payload.as_str()),
                ("onlyAdminCanShareMovie", "false"),
                ("externalIds", ""),
                ("method", "vchat.startConversation"),
                ("format", "JSON"),
                ("application_key", OK_APPLICATION_KEY),
                ("session_key", session.session_key.as_str()),
            ],
            "vchat.startConversation",
        )
        .await?;
    Ok(())
}

async fn get_conversation_params_with<T: CallsTransport>(
    transport: &T,
    session: &ApiSession,
    conversation_id: &str,
) -> Result<Value, VkAuthError> {
    transport
        .post_ok_form(
            &session.api_url,
            &[
                ("conversationId", conversation_id),
                ("method", "vchat.getConversationParams"),
                ("format", "JSON"),
                ("application_key", OK_APPLICATION_KEY),
                ("session_key", session.session_key.as_str()),
            ],
            "vchat.getConversationParams",
        )
        .await
}

async fn hangup_with<T: CallsTransport>(
    transport: &T,
    api_url: &str,
    session_key: &str,
    conversation_id: &str,
) -> Result<(), VkAuthError> {
    let _ = transport
        .post_ok_form(
            api_url,
            &[
                ("conversationId", conversation_id),
                ("reason", "HUNGUP"),
                ("method", "vchat.hangupConversation"),
                ("format", "JSON"),
                ("application_key", OK_APPLICATION_KEY),
                ("session_key", session_key),
            ],
            "vchat.hangupConversation",
        )
        .await?;
    Ok(())
}

async fn force_finish_call_with<T: CallsTransport>(
    transport: &T,
    access_token: &str,
    conversation_id: &str,
) -> Result<(), VkAuthError> {
    let url = format!(
        "https://api.vk.ru/method/calls.forceFinish?v={VK_API_VERSION}&client_id={VK_APP_ID}"
    );
    let _ = transport
        .post_vk_form(
            &url,
            &[("call_id", conversation_id), ("access_token", access_token)],
            "calls.forceFinish",
        )
        .await?;
    Ok(())
}

struct AbandonGuard<T, F: FnOnce(T)> {
    resource: Option<T>,
    on_abandon: Option<F>,
}

impl<T, F: FnOnce(T)> AbandonGuard<T, F> {
    fn new(resource: T, on_abandon: F) -> Self {
        Self {
            resource: Some(resource),
            on_abandon: Some(on_abandon),
        }
    }

    fn disarm(mut self) -> T {
        self.on_abandon = None;
        self.resource
            .take()
            .expect("resource present before disarm")
    }
}

impl<T, F: FnOnce(T)> Drop for AbandonGuard<T, F> {
    fn drop(&mut self) {
        if let (Some(resource), Some(on_abandon)) = (self.resource.take(), self.on_abandon.take()) {
            on_abandon(resource);
        }
    }
}

async fn acquire_with_cancellation_guard<R, C, E, Fut, OnAbandon>(
    resource: R,
    acquire: Fut,
    on_abandon: OnAbandon,
) -> Result<(C, R), E>
where
    Fut: std::future::Future<Output = Result<C, E>>,
    OnAbandon: FnOnce(R),
{
    let guard = AbandonGuard::new(resource, on_abandon);
    let credentials = acquire.await?;
    Ok((credentials, guard.disarm()))
}

fn spawn_bounded_cleanup<F>(timeout: Duration, cleanup: F)
where
    F: std::future::Future<Output = ()> + Send + 'static,
{
    if let Ok(handle) = tokio::runtime::Handle::try_current() {
        handle.spawn(async move {
            let _ = tokio::time::timeout(timeout, cleanup).await;
        });
    }
}

struct ApiSession {
    api_url: String,
    session_key: Zeroizing<String>,
}

/// Async client for authenticated VK Calls session bootstrap and TURN issuance.
#[derive(Clone)]
pub struct VkCallsClient {
    http: Client,
}

impl VkCallsClient {
    pub fn new() -> Result<Self, VkAuthError> {
        let http = Client::builder()
            .https_only(true)
            .no_proxy()
            .redirect(Policy::limited(5))
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(20))
            .user_agent(CHROME_USER_AGENT)
            .build()
            .map_err(|_| VkAuthError::Network)?;
        Ok(Self { http })
    }

    /// Creates a VK Calls room from the authenticated user account and issues
    /// fresh TURN credentials via an independent account Calls session.
    ///
    /// Returns both the credentials and an [`ActiveVkCall`] handle so the caller can
    /// keep the call alive for the lifetime of the relay session and clean it up on stop.
    pub async fn start_and_acquire_turn(
        &self,
        access_token: &str,
    ) -> Result<(IssuedVkTurnCredentials, ActiveVkCall), VkAuthError> {
        start_and_acquire_turn_with(self, access_token).await
    }

    /// One-shot diagnostic check: creates a call, extracts TURN credentials, and
    /// immediately hangs up and finishes the call.
    pub async fn test_turn_credentials(
        &self,
        access_token: &str,
    ) -> Result<IssuedVkTurnCredentials, VkAuthError> {
        let (credentials, active_call) = self.start_and_acquire_turn(access_token).await?;
        active_call.finish(self).await;
        Ok(credentials)
    }

    async fn post_vk_form(
        &self,
        url: &str,
        fields: &[(&str, &str)],
        stage: &'static str,
    ) -> Result<Value, VkAuthError> {
        let response = self
            .http
            .post(url)
            .header("Origin", "https://vk.ru")
            .header("Referer", "https://vk.ru/")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-site", "same-site")
            .form(fields)
            .send()
            .await
            .map_err(|_| VkAuthError::Network)?;

        let json = read_json(response, stage).await?;
        if let Some(code) = extract_api_error_code(&json) {
            return Err(VkAuthError::Api {
                status: 200,
                code,
                stage,
            });
        }
        Ok(json)
    }

    async fn post_ok_form(
        &self,
        api_url: &str,
        fields: &[(&str, &str)],
        stage: &'static str,
    ) -> Result<Value, VkAuthError> {
        let response = self
            .http
            .post(api_url)
            .header("Origin", "https://vk.ru")
            .header("Referer", "https://vk.ru/")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-site", "cross-site")
            .form(fields)
            .send()
            .await
            .map_err(|_| VkAuthError::Network)?;

        let json = read_json(response, stage).await?;
        if let Some(code) = extract_api_error_code(&json) {
            return Err(VkAuthError::Api {
                status: 200,
                code,
                stage,
            });
        }
        Ok(json)
    }
}

async fn read_json(
    mut response: reqwest::Response,
    stage: &'static str,
) -> Result<Value, VkAuthError> {
    let status = response.status();
    let mut data = Zeroizing::new(Vec::new());
    while let Some(chunk) = response.chunk().await.map_err(|_| VkAuthError::Network)? {
        if data.len().saturating_add(chunk.len()) > MAX_RESPONSE_BYTES {
            return Err(VkAuthError::InvalidResponse {
                detail: "response_too_large",
            });
        }
        data.extend_from_slice(&chunk);
    }
    let json: Value = serde_json::from_slice(&data).map_err(|_| {
        if status.is_success() {
            VkAuthError::InvalidResponse {
                detail: "invalid_json",
            }
        } else {
            VkAuthError::Api {
                status: status.as_u16(),
                code: None,
                stage,
            }
        }
    })?;
    if !status.is_success() {
        let code = extract_api_error_code(&json).flatten();
        return Err(VkAuthError::Api {
            status: status.as_u16(),
            code,
            stage,
        });
    }
    Ok(json)
}

/// Validates and normalizes `api_base_url` returned by `messages.getCallToken`.
pub(crate) fn normalize_ok_api_url(raw: &str) -> Result<String, VkAuthError> {
    let mut parsed = Url::parse(raw.trim()).map_err(|_| VkAuthError::InvalidResponse {
        detail: "invalid_api_base_url",
    })?;
    let host = parsed.host_str().ok_or(VkAuthError::InvalidResponse {
        detail: "missing_api_host",
    })?;
    let allowed = host.eq_ignore_ascii_case("calls.okcdn.ru")
        || host.eq_ignore_ascii_case("api.okcdn.ru")
        || (host.to_ascii_lowercase().ends_with(".okcdn.ru")
            && !host.starts_with('.')
            && !host.contains(".."));
    if parsed.scheme() != "https"
        || !allowed
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.port().is_some()
    {
        return Err(VkAuthError::InvalidResponse {
            detail: "disallowed_api_base_url",
        });
    }
    if parsed.path().is_empty() || parsed.path() == "/" {
        parsed.set_path("/fb.do");
    }
    Ok(parsed.to_string())
}

/// Returns `Some(Some(code))` / `Some(None)` if a VK or OK API payload reports an error.
pub(crate) fn extract_api_error_code(json: &Value) -> Option<Option<i64>> {
    if let Some(error) = json.get("error") {
        if !error.is_null() && error != &Value::Bool(false) {
            if let Some(s) = error.as_str() {
                if s.is_empty() {
                    return None;
                }
                return Some(None);
            }
            let code = error
                .get("error_code")
                .or_else(|| error.get("code"))
                .and_then(json_i64);
            return Some(code);
        }
    }
    if let Some(code) = json.get("error_code").and_then(json_i64) {
        if code != 0 {
            return Some(Some(code));
        }
    }
    None
}

fn json_i64(value: &Value) -> Option<i64> {
    value
        .as_i64()
        .or_else(|| value.as_u64().and_then(|v| i64::try_from(v).ok()))
        .or_else(|| value.as_str().and_then(|s| s.parse::<i64>().ok()))
}

/// Parses `turn_server`, `turn_servers`, or `iceServers` from OK Calls response JSON.
pub(crate) fn parse_turn_credentials(
    params: &Value,
) -> Result<IssuedVkTurnCredentials, VkAuthError> {
    if let Some(turn_obj) = params
        .get("turn_server")
        .or_else(|| params.get("turnServer"))
        .and_then(Value::as_object)
    {
        return parse_turn_server_object(turn_obj);
    }

    if let Some(servers) = params
        .get("turn_servers")
        .or_else(|| params.get("iceServers"))
        .and_then(Value::as_array)
    {
        for server in servers {
            if let Some(obj) = server.as_object() {
                if let Ok(creds) = parse_turn_server_object(obj) {
                    return Ok(creds);
                }
            }
        }
    }

    Err(VkAuthError::InvalidResponse {
        detail: "missing_turn_server",
    })
}

fn parse_turn_server_object(
    obj: &serde_json::Map<String, Value>,
) -> Result<IssuedVkTurnCredentials, VkAuthError> {
    let username = obj
        .get("username")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(VkAuthError::InvalidResponse {
            detail: "missing_turn_username",
        })?;
    let password = obj
        .get("credential")
        .or_else(|| obj.get("password"))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .ok_or(VkAuthError::InvalidResponse {
            detail: "missing_turn_credential",
        })?;

    let mut raw_urls: Vec<&str> = Vec::new();
    match obj.get("urls") {
        Some(Value::Array(arr)) => {
            raw_urls.extend(arr.iter().filter_map(Value::as_str).map(str::trim));
        }
        Some(Value::String(s)) => raw_urls.push(s.trim()),
        _ => {}
    }
    if raw_urls.is_empty() {
        if let Some(s) = obj.get("url").and_then(Value::as_str).map(str::trim) {
            raw_urls.push(s);
        }
    }

    let mut uris = Vec::new();
    let mut host_ports = Vec::new();
    let mut seen = HashSet::new();

    for raw in raw_urls {
        if let Some((is_udp, host_port)) = parse_turn_host_port(raw) {
            uris.push(raw.to_owned());
            if is_udp && seen.insert(host_port.clone()) {
                host_ports.push(host_port);
            }
        }
    }

    if host_ports.is_empty() {
        return Err(VkAuthError::InvalidResponse {
            detail: "missing_turn_urls",
        });
    }

    let ttl_secs = obj
        .get("ttl")
        .and_then(json_i64)
        .filter(|&v| v > 0)
        .unwrap_or(DEFAULT_TURN_TTL_SECS);

    Ok(IssuedVkTurnCredentials {
        username: Zeroizing::new(username.to_owned()),
        password: Zeroizing::new(password.to_owned()),
        uris,
        host_ports,
        ttl_secs,
    })
}

/// Parses a TURN URI into `(is_udp, "host:port")`. Plain TURN defaults to UDP.
pub(crate) fn parse_turn_host_port(raw: &str) -> Option<(bool, String)> {
    let (is_tls, rest, default_port) = if let Some(rest) = raw.strip_prefix("turns:") {
        (true, rest, 5349u16)
    } else {
        let rest = raw.strip_prefix("turn:")?;
        (false, rest, 3478u16)
    };

    let (authority, query) = rest.split_once('?').unwrap_or((rest, ""));
    let is_udp = !is_tls
        && url::form_urlencoded::parse(query.as_bytes())
            .filter(|(key, _)| key.eq_ignore_ascii_case("transport"))
            .all(|(_, value)| value.eq_ignore_ascii_case("udp"));
    if authority.is_empty() {
        return None;
    }

    if let Some(after_open) = authority.strip_prefix('[') {
        let close = after_open.find(']')?;
        let ipv6 = after_open[..close].parse::<Ipv6Addr>().ok()?;
        let tail = &after_open[close + 1..];
        let port = if tail.is_empty() {
            default_port
        } else {
            let port_str = tail.strip_prefix(':')?;
            parse_nonzero_port(port_str)?
        };
        return Some((is_udp, format!("[{ipv6}]:{port}")));
    }

    let (host, port) = match authority.rfind(':') {
        Some(colon) => {
            let host = &authority[..colon];
            let port = parse_nonzero_port(&authority[colon + 1..])?;
            (host, port)
        }
        None => (authority, default_port),
    };

    if !is_valid_host(host) {
        return None;
    }
    Some((is_udp, format!("{}:{port}", host.to_ascii_lowercase())))
}

fn parse_nonzero_port(raw: &str) -> Option<u16> {
    if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u16>().ok().filter(|&p| p > 0)
}

fn is_valid_host(host: &str) -> bool {
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    host.bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_turn_server_and_prefers_udp_turn_address() {
        let payload = serde_json::json!({
            "turn_server": {
                "urls": [
                    "turns:turn.okcdn.ru:5349?transport=tcp",
                    "turn:tcp-only.example.com:3478?transport=tcp",
                    "turn:192.0.2.10:3478?transport=udp",
                    "turn:192.0.2.10",
                    "turn:Relay.example.com",
                    "turn:relay.example.com:3478?transport=udp",
                    "turn:[2001:0db8::1]",
                    "turn:[2001:db8::1]:3478?transport=udp"
                ],
                "username": "u1",
                "credential": "p1",
                "ttl": 1800
            }
        });
        let creds = parse_turn_credentials(&payload).expect("should parse");
        assert_eq!(creds.username(), "u1");
        assert_eq!(creds.password(), "p1");
        assert_eq!(creds.server_count(), 3);
        assert_eq!(creds.primary_address(), "192.0.2.10:3478");
        assert_eq!(creds.ttl_secs(), 1800);

        let relay = creds.to_relay_credentials(1_700_000_000);
        assert_eq!(relay.address, "192.0.2.10:3478");
        assert_eq!(
            serde_json::to_value(&relay).unwrap()["extra_addresses"],
            serde_json::json!(["relay.example.com:3478", "[2001:db8::1]:3478"])
        );
        assert_eq!(relay.expires_at, 1_700_001_800);
    }

    #[test]
    fn rejects_turn_credentials_without_a_udp_endpoint() {
        let payload = serde_json::json!({
            "turn_server": {
                "urls": [
                    "turns:relay.example.com:5349",
                    "turn:relay.example.com:3478?transport=tcp"
                ],
                "username": "u",
                "credential": "p"
            }
        });
        assert!(matches!(
            parse_turn_credentials(&payload),
            Err(VkAuthError::InvalidResponse {
                detail: "missing_turn_urls"
            })
        ));
    }

    #[test]
    fn parses_ice_servers_skipping_leading_stun_entry() {
        let payload = serde_json::json!({
            "iceServers": [
                { "urls": "stun:stun.example.com:3478" },
                { "urls": "turn:turn.example.com:3478", "username": "u", "credential": "p" }
            ]
        });
        let creds = parse_turn_credentials(&payload).expect("should parse");
        assert_eq!(creds.primary_address(), "turn.example.com:3478");
    }

    #[test]
    fn turn_uri_parser_handles_ipv6_defaults_and_rejects_invalid() {
        assert_eq!(
            parse_turn_host_port("turn:[2001:db8::1]:3478?transport=udp"),
            Some((true, "[2001:db8::1]:3478".to_owned()))
        );
        assert_eq!(
            parse_turn_host_port("turns:turn.vk.ru"),
            Some((false, "turn.vk.ru:5349".to_owned()))
        );
        assert!(parse_turn_host_port("stun:192.0.2.1:3478").is_none());
        assert!(parse_turn_host_port("turn:192.0.2.1:0").is_none());
        assert!(parse_turn_host_port("turn:[]:3478").is_none());
        assert!(parse_turn_host_port("turn:bad host:3478").is_none());
    }

    #[test]
    fn normalize_ok_api_url_accepts_okcdn_and_rejects_foreign_hosts() {
        assert_eq!(
            normalize_ok_api_url("https://calls.okcdn.ru").unwrap(),
            "https://calls.okcdn.ru/fb.do"
        );
        assert_eq!(
            normalize_ok_api_url("https://calls.okcdn.ru/fb.do").unwrap(),
            "https://calls.okcdn.ru/fb.do"
        );
        assert!(normalize_ok_api_url("http://calls.okcdn.ru").is_err());
        assert!(normalize_ok_api_url("https://evil.example/fb.do").is_err());
        assert!(normalize_ok_api_url("https://calls.okcdn.ru:8443/fb.do").is_err());
    }

    #[test]
    fn detects_vk_and_ok_api_errors() {
        assert_eq!(
            extract_api_error_code(&serde_json::json!({
                "error": { "error_code": 5, "error_msg": "auth failed" }
            })),
            Some(Some(5))
        );
        assert_eq!(
            extract_api_error_code(&serde_json::json!({ "error_code": 102 })),
            Some(Some(102))
        );
        assert_eq!(
            extract_api_error_code(&serde_json::json!({ "error_code": 0, "session_key": "ok" })),
            None
        );
        assert_eq!(
            extract_api_error_code(&serde_json::json!({ "error": null })),
            None
        );
    }

    type StageFuture = Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send>>;
    type StageHandler = Box<dyn FnMut(Option<String>) -> StageFuture + Send>;

    #[derive(Clone)]
    struct ScriptedCallsTransport {
        handlers:
            std::sync::Arc<std::sync::Mutex<std::collections::HashMap<&'static str, StageHandler>>>,
    }

    impl ScriptedCallsTransport {
        fn new(entries: Vec<(&'static str, StageHandler)>) -> Self {
            Self {
                handlers: std::sync::Arc::new(std::sync::Mutex::new(entries.into_iter().collect())),
            }
        }

        fn dispatch(&self, stage: &'static str, fields: &[(&str, &str)]) -> StageFuture {
            let call_id = fields
                .iter()
                .find(|(k, _)| *k == "conversationId" || *k == "call_id")
                .map(|(_, v)| (*v).to_owned());
            let mut guard = self.handlers.lock().unwrap_or_else(|p| p.into_inner());
            let handler = guard
                .get_mut(stage)
                .unwrap_or_else(|| panic!("unexpected transport stage: {stage}"));
            handler(call_id)
        }
    }

    impl CallsTransport for ScriptedCallsTransport {
        fn post_vk_form<'a>(
            &'a self,
            _url: &'a str,
            fields: &'a [(&'a str, &'a str)],
            stage: &'static str,
        ) -> Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send + 'a>> {
            self.dispatch(stage, fields)
        }

        fn post_ok_form<'a>(
            &'a self,
            _api_url: &'a str,
            fields: &'a [(&'a str, &'a str)],
            stage: &'static str,
        ) -> Pin<Box<dyn Future<Output = Result<Value, VkAuthError>> + Send + 'a>> {
            self.dispatch(stage, fields)
        }
    }

    fn base_transport_stages() -> Vec<(&'static str, StageHandler)> {
        vec![
            (
                "messages.getCallToken",
                Box::new(|_| {
                    Box::pin(async {
                        Ok(serde_json::json!({
                            "response": {
                                "token": "call-token-1",
                                "api_base_url": "https://calls.okcdn.ru"
                            }
                        }))
                    })
                }),
            ),
            (
                "auth.anonymLogin",
                Box::new(|_| {
                    Box::pin(async { Ok(serde_json::json!({ "session_key": "sess-1" })) })
                }),
            ),
            (
                "system.getInfo",
                Box::new(|_| {
                    Box::pin(async { Ok(serde_json::json!({ "serverTime": 1_750_000 })) })
                }),
            ),
        ]
    }

    #[tokio::test]
    async fn delayed_start_conversation_cancelled_finishes_original_conversation_once() {
        use std::sync::{Arc, Mutex};

        let (start_tx, start_rx) = tokio::sync::oneshot::channel::<String>();
        let mut start_tx = Some(start_tx);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let mut done_tx = Some(done_tx);
        let hangups: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let finishes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let hangups_write = Arc::clone(&hangups);
        let finishes_write = Arc::clone(&finishes);

        let mut stages = base_transport_stages();
        stages.push((
            "vchat.startConversation",
            Box::new(move |conv_id| {
                let id = conv_id.expect("conversationId");
                let tx = start_tx.take().expect("start sent once");
                Box::pin(async move {
                    let _ = tx.send(id);
                    std::future::pending::<Result<Value, VkAuthError>>().await
                })
            }),
        ));
        stages.push((
            "vchat.hangupConversation",
            Box::new(move |conv_id| {
                let id = conv_id.expect("conversationId");
                hangups_write.lock().unwrap().push(id);
                Box::pin(async { Ok(serde_json::json!({})) })
            }),
        ));
        stages.push((
            "calls.forceFinish",
            Box::new(move |call_id| {
                let id = call_id.expect("call_id");
                finishes_write.lock().unwrap().push(id);
                let tx = done_tx.take().expect("forceFinish sent once");
                Box::pin(async move {
                    let _ = tx.send(());
                    Ok(serde_json::json!({ "response": 1 }))
                })
            }),
        ));
        let transport = ScriptedCallsTransport::new(stages);

        let acquire = tokio::spawn(async move {
            start_and_acquire_turn_with(&transport, "vk1.a.test-token").await
        });
        let started_id = start_rx.await.expect("startConversation must be sent");
        acquire.abort();
        let _ = acquire.await;
        tokio::time::timeout(Duration::from_secs(2), done_rx)
            .await
            .expect("cleanup must complete promptly")
            .expect("forceFinish signal");

        assert_eq!(*hangups.lock().unwrap(), vec![started_id.clone()]);
        assert_eq!(*finishes.lock().unwrap(), vec![started_id]);
    }

    #[tokio::test]
    async fn worker_failure_cleanup_finishes_both_steps_after_caller_exits() {
        use std::sync::{Arc, Mutex};

        let (release_tx, release_rx) = tokio::sync::oneshot::channel::<()>();
        let mut release_rx = Some(release_rx);
        let (done_tx, done_rx) = tokio::sync::oneshot::channel::<()>();
        let mut done_tx = Some(done_tx);
        let started_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let started_write = Arc::clone(&started_id);
        let hangups: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let finishes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let hangups_write = Arc::clone(&hangups);
        let finishes_write = Arc::clone(&finishes);

        let mut stages = base_transport_stages();
        stages.push((
            "vchat.startConversation",
            Box::new(move |conv_id| {
                *started_write.lock().unwrap() = conv_id;
                Box::pin(async { Ok(serde_json::json!({})) })
            }),
        ));
        stages.push((
            "vchat.getConversationParams",
            Box::new(|_| Box::pin(async { Err(VkAuthError::Network) })),
        ));
        stages.push((
            "vchat.hangupConversation",
            Box::new(move |conv_id| {
                let id = conv_id.expect("conversationId");
                let gate = release_rx.take().expect("hangup called once");
                let hangups_write = Arc::clone(&hangups_write);
                Box::pin(async move {
                    let _ = gate.await;
                    hangups_write.lock().unwrap().push(id);
                    Ok(serde_json::json!({}))
                })
            }),
        ));
        stages.push((
            "calls.forceFinish",
            Box::new(move |call_id| {
                let id = call_id.expect("call_id");
                finishes_write.lock().unwrap().push(id);
                let tx = done_tx.take().expect("forceFinish called once");
                Box::pin(async move {
                    let _ = tx.send(());
                    Ok(serde_json::json!({ "response": 1 }))
                })
            }),
        ));
        let transport = ScriptedCallsTransport::new(stages);

        let outcome = start_and_acquire_turn_with(&transport, "vk1.a.test-token").await;
        let _ = release_tx.send(());
        tokio::time::timeout(Duration::from_secs(2), done_rx)
            .await
            .expect("cleanup must finish after caller exits")
            .expect("forceFinish signal");
        let conv_id = started_id.lock().unwrap().clone().expect("started id");

        assert!(matches!(outcome, Err(VkAuthError::Network)));
        assert_eq!(*hangups.lock().unwrap(), vec![conv_id.clone()]);
        assert_eq!(*finishes.lock().unwrap(), vec![conv_id]);
    }

    fn record_cleanup_stages(
        stages: &mut Vec<(&'static str, StageHandler)>,
        hangups: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        finishes: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
        done_tx: Option<tokio::sync::oneshot::Sender<()>>,
    ) {
        let mut done_tx = done_tx;
        stages.push((
            "vchat.hangupConversation",
            Box::new(move |conv_id| {
                hangups
                    .lock()
                    .unwrap()
                    .push(conv_id.expect("conversationId"));
                Box::pin(async { Ok(serde_json::json!({})) })
            }),
        ));
        stages.push((
            "calls.forceFinish",
            Box::new(move |call_id| {
                finishes.lock().unwrap().push(call_id.expect("call_id"));
                let tx = done_tx.take();
                Box::pin(async move {
                    if let Some(tx) = tx {
                        let _ = tx.send(());
                    }
                    Ok(serde_json::json!({ "response": 1 }))
                })
            }),
        ));
    }

    #[tokio::test]
    async fn successful_start_and_acquire_turn_transfers_active_call_without_early_finish() {
        use std::sync::{Arc, Mutex};

        let started_id: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
        let started_write = Arc::clone(&started_id);
        let hangups: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let finishes: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));

        let mut stages = base_transport_stages();
        stages.push((
            "vchat.startConversation",
            Box::new(move |conv_id| {
                *started_write.lock().unwrap() = conv_id;
                Box::pin(async { Ok(serde_json::json!({})) })
            }),
        ));
        stages.push((
            "vchat.getConversationParams",
            Box::new(|_| {
                Box::pin(async {
                    Ok(serde_json::json!({
                        "turn_server": {
                            "urls": ["turn:198.51.100.10:3478?transport=udp"],
                            "username": "u1",
                            "credential": "p1",
                            "ttl": 900
                        }
                    }))
                })
            }),
        ));
        record_cleanup_stages(
            &mut stages,
            Arc::clone(&hangups),
            Arc::clone(&finishes),
            None,
        );
        let transport = ScriptedCallsTransport::new(stages);

        let (creds, active_call) = start_and_acquire_turn_with(&transport, "vk1.a.test-token")
            .await
            .expect("acquisition should succeed");
        tokio::task::yield_now().await;
        let expected_id = started_id.lock().unwrap().clone().expect("started id");
        let early_hangups = hangups.lock().unwrap().len();
        let early_finishes = finishes.lock().unwrap().len();
        finish_call_with(&transport, &active_call).await;

        assert_eq!(creds.primary_address(), "198.51.100.10:3478");
        assert_eq!(active_call.conversation_id, expected_id);
        assert_eq!(early_hangups, 0);
        assert_eq!(early_finishes, 0);
        assert_eq!(*hangups.lock().unwrap(), vec![expected_id.clone()]);
        assert_eq!(*finishes.lock().unwrap(), vec![expected_id]);
    }
}
