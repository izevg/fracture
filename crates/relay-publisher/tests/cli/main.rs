use serde_json::json;
use std::fs;
use std::net::{SocketAddr, TcpListener};
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tempfile::{tempdir, TempDir};

fn credentials(listen: SocketAddr) -> TempDir {
    let directory = tempdir().unwrap();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = json!({
        "listen": listen,
        "upstream": upstream.local_addr().unwrap(),
        "origin_host": "subscription.example.invalid",
        "ticket_ttl_secs": 30,
        "subscriptions": [],
    });
    fs::write(
        directory.path().join("publisher.json"),
        serde_json::to_vec(&config).unwrap(),
    )
    .unwrap();
    fs::write(directory.path().join("ticket-key"), [31; 32]).unwrap();
    directory
}

fn publisher(credentials: &TempDir) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_relay-publisher"));
    command.env("CREDENTIALS_DIRECTORY", credentials.path());
    command
}

#[test]
fn check_accepts_valid_credentials_even_when_the_port_is_in_use() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let credentials = credentials(listener.local_addr().unwrap());

    let output = publisher(&credentials).arg("--check").output().unwrap();

    assert!(output.status.success());
}

#[test]
fn unsupported_argument_is_rejected() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let credentials = credentials(listener.local_addr().unwrap());

    let output = publisher(&credentials)
        .arg("--unsupported")
        .output()
        .unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid publisher inventory"));
}

#[test]
fn check_rejects_an_invalid_ticket_key() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let credentials = credentials(listener.local_addr().unwrap());
    fs::write(credentials.path().join("ticket-key"), b"invalid length").unwrap();

    let output = publisher(&credentials).arg("--check").output().unwrap();

    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("invalid publisher ticket key"));
}

#[test]
fn describes_a_subscription_with_an_eligible_profile_without_emitting_its_link() {
    let directory = tempdir().unwrap();
    let fixture: serde_json::Value = serde_json::from_str(include_str!(
        "../../../proxy-core/tests/relay/fixture_v1.json"
    ))
    .unwrap();
    let body = fixture["raw_subscription_body"].as_str().unwrap();
    let subscription = directory.path().join("subscription");
    fs::write(&subscription, body).unwrap();

    let output = Command::new(env!("CARGO_BIN_EXE_relay-publisher"))
        .env_remove("CREDENTIALS_DIRECTORY")
        .arg("--describe-subscription")
        .arg(subscription)
        .output()
        .unwrap();

    assert!(output.status.success());
    let description: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        description,
        json!({
            "subscription_digest": fixture["subscription_digest"],
            "profiles": [{
                "profile_identity": fixture["profile_identity"],
                "outbound_digest": fixture["outbound_digest"],
            }],
        })
    );
}

struct RunningPublisher(Child);

impl Drop for RunningPublisher {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test]
async fn normal_invocation_serves_the_configured_listener() {
    let reservation = TcpListener::bind("127.0.0.1:0").unwrap();
    let listen = reservation.local_addr().unwrap();
    let credentials = credentials(listen);
    drop(reservation);

    let mut child = RunningPublisher(
        publisher(&credentials)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(300))
        .build()
        .unwrap();
    let url = format!("http://{listen}/sub/unconfigured");

    let response = 'request: {
        for _ in 0..80 {
            assert!(
                child.0.try_wait().unwrap().is_none(),
                "publisher exited before serving"
            );
            if let Ok(response) = client.get(&url).send().await {
                break 'request response;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("publisher did not serve the configured listener");
    };

    assert_eq!(response.status(), reqwest::StatusCode::NOT_FOUND);
}
