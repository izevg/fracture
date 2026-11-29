mod authority;
mod discovery;
mod inventory;

use discovery::Publisher;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use std::io;

pub use inventory::describe_subscription;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

#[derive(Debug, Error)]
pub enum Error {
    #[error("invalid publisher inventory")]
    Config,
    #[error("invalid publisher ticket key")]
    TicketKey,
    #[error("private subscription upstream unavailable")]
    Upstream,
    #[error("could not serialize manifest")]
    Manifest,
    #[error("could not open or read subscription input (limit: 2 MiB)")]
    SubscriptionInput,
    #[error("could not write subscription fingerprints")]
    SubscriptionOutput,
    #[error("publisher listener unavailable")]
    Listener(#[from] io::Error),
}

pub fn validate(config: &[u8], ticket_key: &[u8]) -> Result<SocketAddr, Error> {
    let config = inventory::Config::parse(config)?;
    let address = config.listen;
    Publisher::new(config, ticket_key)?;
    Ok(address)
}

pub async fn serve(listener: TcpListener, config: &[u8], ticket_key: &[u8]) -> Result<(), Error> {
    let config = inventory::Config::parse(config)?;
    if listener.local_addr()? != config.listen {
        return Err(Error::Config);
    }
    let publisher = Arc::new(Publisher::new(config, ticket_key)?);
    let slots = Arc::new(Semaphore::new(128));
    loop {
        let (stream, _) = listener.accept().await?;
        let Ok(slot) = slots.clone().try_acquire_owned() else {
            continue;
        };
        let publisher = publisher.clone();
        tokio::spawn(async move {
            let _slot = slot;
            let service = service_fn(move |request| {
                let publisher = publisher.clone();
                async move { publisher.handle(request).await }
            });
            let _ = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(Duration::from_secs(5))
                .max_buf_size(24 * 1024)
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}
