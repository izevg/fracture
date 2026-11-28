use std::net::Ipv4Addr;

use proxy_core::xray::config::MAX_INBOUND_PORT_FOR_METRICS;
use tokio::net::TcpListener;

/// Reserves an inbound port that also leaves room for the Xray metrics port.
pub(crate) async fn reserve_inbound() -> TcpListener {
    // Keep rejected sockets open so the OS cannot immediately allocate them again.
    let mut rejected = Vec::new();
    loop {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .expect("reserve a test inbound port");
        if listener.local_addr().expect("inbound address").port() <= MAX_INBOUND_PORT_FOR_METRICS {
            return listener;
        }
        rejected.push(listener);
    }
}
