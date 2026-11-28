#![cfg(target_os = "linux")]

use std::num::NonZeroU16;

use proxy_core::consts::net::DEFAULT_MIXED_PORT;
use proxy_core::state::desktop_proxy::{
    DesktopProxyAttach, DesktopProxyCommand, DesktopProxyRegistration, DesktopProxyResult,
};
use proxy_core::{IpcCommand, IpcResponse};
use proxy_ipc::desktop_proxy::{accept_connections, DesktopProxyClient};
use proxy_ipc::{read_frame, write_frame, IpcClient, PlatformListener, PlatformStream};

#[tokio::test]
async fn regular_commands_still_use_the_existing_framing() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = directory.path().join("ipc.sock");
    let listener = PlatformListener::bind(&endpoint).await.unwrap();
    let server = tokio::spawn(async move {
        accept_connections(
            &listener,
            |command, _, _| async move {
                assert_eq!(command, IpcCommand::GetStatus);
                vec![IpcResponse::ok()]
            },
            |_| async { panic!("ordinary client cannot enter desktop proxy protocol") },
        )
        .await
    });
    let mut client = IpcClient::connect_to(endpoint.to_str().unwrap())
        .await
        .unwrap();

    let responses = client.call(IpcCommand::GetStatus).await.unwrap();

    assert_eq!(responses, vec![IpcResponse::Ok]);
    server.abort();
}

#[tokio::test]
async fn mismatched_attach_version_is_rejected_before_dispatch() {
    let directory = tempfile::tempdir().unwrap();
    let endpoint = directory.path().join("ipc.sock");
    let listener = PlatformListener::bind(&endpoint).await.unwrap();
    let server = tokio::spawn(async move {
        accept_connections(
            &listener,
            |_, _, _| async { panic!("attach cannot enter ordinary command processing") },
            |_| async { panic!("unknown versions cannot register") },
        )
        .await
    });
    let mut client = PlatformStream::connect(endpoint).await.unwrap();
    let request =
        serde_json::to_vec(&DesktopProxyAttach::DesktopProxySession { version: u8::MAX }).unwrap();

    write_frame(&mut client, &request).await.unwrap();
    let response = read_frame(&mut client).await.unwrap();

    assert_eq!(
        serde_json::from_slice::<DesktopProxyRegistration>(&response).unwrap(),
        DesktopProxyRegistration::Rejected
    );
    server.abort();
}

#[tokio::test]
#[ignore = "requires a non-root Linux account"]
async fn session_client_rejects_an_unprivileged_socket_owner() {
    assert_ne!(unsafe { libc::geteuid() }, 0);
    let directory = tempfile::tempdir().unwrap();
    let endpoint = directory.path().join("ipc.sock");
    let _listener = PlatformListener::bind(&endpoint).await.unwrap();

    let result = DesktopProxyClient::connect_to(endpoint).await;

    assert!(matches!(
        result,
        Err(proxy_ipc::IpcError::Io(error))
            if error.kind() == std::io::ErrorKind::PermissionDenied
    ));
}

#[test]
fn operations_have_a_nonzero_port_and_typed_acknowledgements() {
    let request = DesktopProxyCommand::Apply {
        port: NonZeroU16::new(DEFAULT_MIXED_PORT).unwrap(),
        bypass: vec!["*.internal.invalid".into()],
    };
    let invalid = br#"{"operation":"apply","port":0,"bypass":[]}"#;

    let valid = serde_json::to_vec(&request).unwrap();

    assert_eq!(
        serde_json::from_slice::<DesktopProxyCommand>(&valid).unwrap(),
        request
    );
    assert!(serde_json::from_slice::<DesktopProxyCommand>(invalid).is_err());
    assert_eq!(
        serde_json::to_value(DesktopProxyResult::Applied).unwrap(),
        serde_json::json!({"result": "applied"})
    );
}
