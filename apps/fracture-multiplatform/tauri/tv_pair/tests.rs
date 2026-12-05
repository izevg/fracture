use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::mobile::persistence::{read_subscription_file, write_subscription_file};
use crate::mobile::{build_android_config_preview, AndroidRouting, StoredMobileSubscription};
use crate::relay_auth::parse_manual_vk_redirect;
use proxy_core::consts::net::DEFAULT_MIXED_PORT;

use super::{server, TvPairingMode, TvPairingReceivedPayload};

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const CODE: &str = "482-917";
const URL: &str = "https://sub.example.test/profile";
const BODY: &str =
    "vless://9b87f401-4ae5-4bb5-b751-69f6a39e9519@edge.example.test:443?type=tcp&security=reality&pbk=abc#TV";

struct Fixture {
    port: u16,
    task: JoinHandle<()>,
    received: Arc<Mutex<Vec<TvPairingReceivedPayload>>>,
}

impl Fixture {
    async fn start() -> Self {
        Self::start_with(TvPairingMode::Subscription, Duration::from_secs(5)).await
    }

    async fn start_with(mode: TvPairingMode, lifetime: Duration) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let received = Arc::new(Mutex::new(Vec::new()));
        let events = received.clone();
        let task = tokio::spawn(server::serve(
            listener,
            server::Credentials {
                token: TOKEN.into(),
                code: CODE.into(),
                mode,
                code_attempts: Default::default(),
            },
            lifetime,
            move |payload| {
                events.lock().unwrap().push(payload);
                true
            },
        ));
        Self {
            port,
            task,
            received,
        }
    }

    async fn request(&self, request: &str) -> String {
        let mut connection = TcpStream::connect(("127.0.0.1", self.port)).await.unwrap();
        connection.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        tokio::time::timeout(
            Duration::from_secs(3),
            connection.read_to_string(&mut response),
        )
        .await
        .unwrap()
        .unwrap();
        response
    }

    async fn submit(&self, body: &str) -> String {
        self.request(&format!(
            "POST /api/submit HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )).await
    }

    async fn page(&self, path: &str) -> String {
        self.request(&format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n"))
            .await
    }

    fn take_delivery(
        &self,
        mode: TvPairingMode,
        kind: &str,
        value: &str,
    ) -> TvPairingReceivedPayload {
        let mut deliveries = self.received.lock().unwrap();
        assert_eq!(deliveries.len(), 1, "pairing is single-use");
        let delivery = deliveries.pop().unwrap();
        assert_eq!(delivery.mode, mode);
        assert_eq!(delivery.payload_kind, kind);
        assert_eq!(delivery.value, value);
        delivery
    }

    async fn assert_closed(&mut self) {
        tokio::time::timeout(Duration::from_secs(1), &mut self.task)
            .await
            .expect("pairing task still running")
            .expect("pairing task panicked");
        let error = TcpStream::connect(("127.0.0.1", self.port))
            .await
            .expect_err("pairing listener still accepts connections");
        assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
    }
}

fn assert_private_page(response: &str) -> &str {
    let (headers, html) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert!(headers.contains("Content-Type: text/html; charset=utf-8\r\n"));
    assert!(headers.contains("\r\nCache-Control: no-store\r\n"));
    assert!(headers.contains("\r\nContent-Security-Policy: default-src 'none';"));
    assert!(headers.contains("connect-src 'self'"));

    // Inspect visible markup separately from the script and its wire protocol identifiers.
    let form = html
        .split_once("<script>")
        .unwrap()
        .0
        .replace("vk_token", "");
    for term in ["vk", "telemost", "turn", "sfu"] {
        assert!(
            !form.to_ascii_lowercase().contains(term),
            "unexpected term {term}"
        );
    }
    assert!(html.contains("Отправить на телевизор"));
    assert!(html.contains("fetch('/api/submit'"));
    html
}

fn assert_accepted(response: &str) {
    let (headers, body) = response.split_once("\r\n\r\n").unwrap();
    assert!(headers.starts_with("HTTP/1.1 200 OK\r\n"));
    assert_eq!(body, r#"{"ok":true}"#);
}

fn persist(delivery: TvPairingReceivedPayload, fetched_body: &str) -> StoredMobileSubscription {
    // The URL flow retrieves the body before saving. Use the same sample as the raw body
    // flow so both exercise the real profile builder and private disk storage offline.
    let (content, subscription_url) = if delivery.payload_kind == "url" {
        (fetched_body.to_owned(), Some(delivery.value))
    } else {
        (delivery.value, None)
    };
    let preview = build_android_config_preview(
        &content,
        DEFAULT_MIXED_PORT,
        None,
        None,
        true,
        &AndroidRouting::default(),
    )
    .expect("valid VLESS profile");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("mobile-foundation/subscription.json");
    write_subscription_file(
        &path,
        &StoredMobileSubscription {
            content,
            port: DEFAULT_MIXED_PORT,
            selected_profile_tag: preview.selected_profile_tag.clone(),
            preview,
            source_kind: delivery.payload_kind,
            subscription_url,
        },
    )
    .unwrap();
    read_subscription_file(&path)
        .unwrap()
        .expect("subscription on disk")
}

#[tokio::test]
async fn expired_session_closes_listener() {
    let mut fixture =
        Fixture::start_with(TvPairingMode::Subscription, Duration::from_millis(250)).await;
    assert_private_page(&fixture.page("/pair").await);
    let mut idle = TcpStream::connect(("127.0.0.1", fixture.port))
        .await
        .unwrap();
    idle.write_all(b"GET /pair HTTP/1.1\r\n").await.unwrap();

    fixture.assert_closed().await;
    let mut byte = [0];
    let result = tokio::time::timeout(Duration::from_secs(1), idle.read(&mut byte))
        .await
        .expect("idle pairing client leaked past session expiry");
    assert!(matches!(result, Ok(0)) || result.is_err());
    assert!(fixture.received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn signaling_qr_token_delivers_input_accepted_by_the_auth_parser() {
    let mut fixture = Fixture::start_with(TvPairingMode::VkAuth, Duration::from_secs(5)).await;
    let response = fixture.page(&format!("/pair?t={TOKEN}")).await;
    let page = assert_private_page(&response);
    assert!(page.contains("<h1>Передача токена сигнального канала</h1>"));
    assert!(page.contains(r#"data-kind="vk_token""#));
    assert!(page.contains(&format!(r#"id="token" type="hidden" value="{TOKEN}""#)));

    let wrong = fixture
        .submit(&format!(
            r#"{{"token":"{TOKEN}","payload_kind":"url","value":"https://example.test/sub"}}"#
        ))
        .await;
    assert!(wrong.starts_with("HTTP/1.1 400"));
    assert!(fixture.received.lock().unwrap().is_empty());

    let valid = fixture
        .submit(&format!(
            r#"{{"token":"{TOKEN}","payload_kind":"vk_token","value":" vk1.a.synthetic_test-token "}}"#
        ))
        .await;
    assert_accepted(&valid);
    let received = fixture.take_delivery(
        TvPairingMode::VkAuth,
        "vk_token",
        "vk1.a.synthetic_test-token",
    );
    let parsed = parse_manual_vk_redirect(&received.value).expect("valid signaling token");
    assert_eq!(parsed.access_token.as_str(), "vk1.a.synthetic_test-token");
    assert_eq!(parsed.user_id, None);
    assert_eq!(parsed.expires_in_secs, None);
    fixture.assert_closed().await;
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[tokio::test]
async fn subscription_qr_token_delivers_url_for_disk_persistence_and_closes_listener() {
    let mut fixture = Fixture::start().await;
    let response = fixture.page(&format!("/pair?t={TOKEN}")).await;
    let page = assert_private_page(&response);
    assert!(page.contains(&format!(r#"id="token" type="hidden" value="{TOKEN}""#)));
    assert!(!page.contains(CODE));
    let wrong = fixture
        .submit(&format!(
            r#"{{"token":"{TOKEN}","payload_kind":"vk_token","value":"dummy"}}"#
        ))
        .await;
    assert!(wrong.starts_with("HTTP/1.1 400"));
    assert!(fixture.received.lock().unwrap().is_empty());

    let response = fixture
        .submit(&format!(
            r#"{{"token":"{TOKEN}","payload_kind":"url","value":"{URL}"}}"#
        ))
        .await;

    assert_accepted(&response);
    fixture.assert_closed().await;
    let saved = persist(
        fixture.take_delivery(TvPairingMode::Subscription, "url", URL),
        BODY,
    );
    assert_eq!(saved.subscription_url.as_deref(), Some(URL));
    assert_eq!(saved.source_kind, "url");
    assert_eq!(saved.content, BODY);
    assert_eq!(saved.preview.capabilities.supported_profile_count, 1);
}

#[tokio::test]
async fn wrong_token_is_forbidden() {
    let fixture = Fixture::start().await;
    let response = fixture.submit(r#"{"token":"0123456789abcdef0123456789abcdee","payload_kind":"url","value":"https://example.test/sub"}"#).await;

    assert!(response.starts_with("HTTP/1.1 403"));
    assert!(fixture.received.lock().unwrap().is_empty());
    assert!(!fixture.task.is_finished());
}

#[tokio::test]
async fn oversized_body_is_rejected_before_reading_it() {
    let fixture = Fixture::start().await;
    let response = fixture.request("POST /api/submit HTTP/1.1\r\nHost: localhost\r\nContent-Type: application/json\r\nContent-Length: 4194305\r\n\r\n").await;

    assert!(response.starts_with("HTTP/1.1 413"));
    assert!(fixture.received.lock().unwrap().is_empty());
}

#[tokio::test]
async fn manual_pairing_code_delivers_raw_body_for_disk_persistence() {
    let mut fixture = Fixture::start().await;
    let html = fixture.page("/pair").await;
    let page = assert_private_page(&html);
    assert!(page.contains(r#"id="code" required inputmode="numeric""#));
    assert!(!page.contains(TOKEN));
    assert!(!page.contains(CODE));

    let wrong = fixture
        .submit(&format!(
            r#"{{"pairing_code":"000-000","payload_kind":"body","value":"{BODY}"}}"#
        ))
        .await;
    assert!(wrong.starts_with("HTTP/1.1 403"));
    assert!(fixture.received.lock().unwrap().is_empty());

    let response = fixture
        .submit(&format!(
            r#"{{"pairing_code":"{CODE}","payload_kind":"body","value":"{BODY}"}}"#
        ))
        .await;

    assert_accepted(&response);
    fixture.assert_closed().await;
    let saved = persist(
        fixture.take_delivery(TvPairingMode::Subscription, "body", BODY),
        "",
    );
    assert_eq!(saved.subscription_url, None);
    assert_eq!(saved.source_kind, "body");
    assert_eq!(saved.content, BODY);
    assert_eq!(saved.preview.capabilities.supported_profile_count, 1);
}

#[tokio::test]
async fn manual_code_attempt_limit_keeps_qr_token_usable() {
    let mut fixture = Fixture::start().await;
    let wrong = format!(r#"{{"pairing_code":"000-000","payload_kind":"url","value":"{URL}"}}"#);
    for attempt in 1..=60 {
        assert!(
            fixture.submit(&wrong).await.starts_with("HTTP/1.1 403"),
            "attempt {attempt}"
        );
    }
    let correct = format!(r#"{{"pairing_code":"{CODE}","payload_kind":"url","value":"{URL}"}}"#);
    assert!(fixture
        .submit(&correct)
        .await
        .starts_with("HTTP/1.1 429 Too Many Requests"));
    assert!(fixture.received.lock().unwrap().is_empty());
    assert_accepted(
        &fixture
            .submit(&format!(
                r#"{{"token":"{TOKEN}","payload_kind":"url","value":"{URL}"}}"#
            ))
            .await,
    );
    fixture.take_delivery(TvPairingMode::Subscription, "url", URL);
    fixture.assert_closed().await;
}
