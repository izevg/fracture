//! Unix peer-credential resolution with an injected console-user resolver.

#![cfg(unix)]

use std::sync::Arc;

use proxy_core::{IpcCommand, IpcResponse};
use proxy_ipc::{
    accept_connections_with_resolver, read_frame, write_frame, FixedConsoleUserResolver,
    PeerIdentity, PlatformListener, PlatformStream,
};
use tokio::sync::oneshot;

#[tokio::test]
async fn same_uid_is_unprivileged_when_resolver_says_not_console() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("fracture-peer.sock");
    let listener = PlatformListener::bind(&path)
        .await
        .expect("bind temp socket");

    let resolver = Arc::new(FixedConsoleUserResolver {
        console_session_id: None,
        console_user_id: Some("0".to_string()),
        socket_group_uids: Vec::new(),
    });
    let (tx, rx) = oneshot::channel::<PeerIdentity>();
    let tx = Arc::new(std::sync::Mutex::new(Some(tx)));

    let server = tokio::spawn(async move {
        let _ = accept_connections_with_resolver(&listener, resolver, move |_cmd, peer| {
            let tx = Arc::clone(&tx);
            async move {
                if let Some(sender) = tx.lock().expect("lock").take() {
                    let _ = sender.send(peer);
                }
                vec![IpcResponse::ok()]
            }
        })
        .await;
    });

    let mut client = PlatformStream::connect(&path).await.expect("connect");
    write_frame(
        &mut client,
        &serde_json::to_vec(&IpcCommand::GetStatus).expect("serialize"),
    )
    .await
    .expect("write");
    let payload = read_frame(&mut client).await.expect("read");
    let response: IpcResponse = serde_json::from_slice(&payload).expect("decode");
    assert_eq!(response, IpcResponse::Ok);

    let peer = tokio::time::timeout(std::time::Duration::from_secs(2), rx)
        .await
        .expect("peer identity timed out")
        .expect("peer identity dropped");

    let uid = unsafe { libc::getuid() };
    assert_eq!(peer.uid_or_sid, uid.to_string());
    assert!(
        !peer.is_console_user,
        "resolver marked a different console uid"
    );
    if uid != 0 {
        assert!(!peer.is_admin);
        assert!(!peer.can_mutate());
    }

    drop(client);
    server.abort();
}

#[tokio::test]
async fn same_uid_is_console_when_resolver_matches() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("fracture-peer-console.sock");
    let listener = PlatformListener::bind(&path)
        .await
        .expect("bind temp socket");

    let uid = unsafe { libc::getuid() };
    let resolver = Arc::new(FixedConsoleUserResolver {
        console_session_id: None,
        console_user_id: Some(uid.to_string()),
        socket_group_uids: Vec::new(),
    });
    let (tx, rx) = oneshot::channel::<PeerIdentity>();
    let tx = Arc::new(std::sync::Mutex::new(Some(tx)));

    let server = tokio::spawn(async move {
        let _ = accept_connections_with_resolver(&listener, resolver, move |_cmd, peer| {
            let tx = Arc::clone(&tx);
            async move {
                if let Some(sender) = tx.lock().expect("lock").take() {
                    let _ = sender.send(peer);
                }
                vec![IpcResponse::ok()]
            }
        })
        .await;
    });

    let mut client = PlatformStream::connect(&path).await.expect("connect");
    write_frame(
        &mut client,
        &serde_json::to_vec(&IpcCommand::GetStatus).expect("serialize"),
    )
    .await
    .expect("write");
    let _ = read_frame(&mut client).await.expect("read");

    let peer = tokio::time::timeout(std::time::Duration::from_secs(2), rx)
        .await
        .expect("peer identity timed out")
        .expect("peer identity dropped");

    assert!(peer.is_console_user);
    assert!(peer.can_mutate());
    assert_eq!(peer.uid_or_sid, uid.to_string());

    drop(client);
    server.abort();
}
