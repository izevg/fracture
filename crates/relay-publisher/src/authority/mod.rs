use bytes::{Bytes, BytesMut};
use hmac::{Hmac, KeyInit, Mac};
use hyper::header::{
    HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_ENCODING, CONTENT_ENCODING, HOST, USER_AGENT,
};
use hyper::StatusCode;
use proxy_core::relay::{subscription_digest, Digest256, PublisherId};
use sha2::Sha256;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use uuid::Uuid;

pub(crate) const MAX_BODY_BYTES: usize = 2 * 1024 * 1024;
const MAX_TICKETS: usize = 1024;

pub struct Upstream {
    client: reqwest::Client,
    base: String,
    origin_host: HeaderValue,
}

#[derive(Clone)]
pub struct Representation(HeaderMap);

pub struct SubscriptionResponse {
    pub status: StatusCode,
    pub headers: HeaderMap,
    pub body: Bytes,
}

pub struct Tickets {
    tickets: Mutex<HashMap<String, Ticket>>,
    signer: Hmac<Sha256>,
    ttl: Duration,
}

#[derive(Clone)]
pub struct Ticket {
    pub target: String,
    pub subscriber_id: PublisherId,
    pub revision: u64,
    pub digest: Digest256,
    pub representation: Representation,
    deadline: Instant,
}

pub enum TicketLookup {
    Missing,
    Expired,
    Present(Ticket),
}

impl Ticket {
    pub fn is_current(&self) -> bool {
        self.deadline > Instant::now()
    }
}

impl Upstream {
    pub fn new(socket: SocketAddr, origin_host: &str) -> Result<Self, crate::Error> {
        let client = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .no_gzip()
            .no_deflate()
            .no_brotli()
            .no_zstd()
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(7))
            .build()
            .map_err(|_| crate::Error::Upstream)?;
        let origin_host = HeaderValue::from_str(origin_host).map_err(|_| crate::Error::Config)?;
        Ok(Self {
            client,
            base: format!("http://{socket}"),
            origin_host,
        })
    }

    pub async fn fetch(
        &self,
        target: &str,
        representation: &Representation,
    ) -> Result<SubscriptionResponse, crate::Error> {
        let mut response = self
            .client
            .get(format!("{}{target}", self.base))
            .headers(representation.0.clone())
            .header(HOST, &self.origin_host)
            .header(ACCEPT_ENCODING, "identity")
            .header("x-forwarded-proto", "https")
            .send()
            .await
            .map_err(|_| crate::Error::Upstream)?;
        if response
            .content_length()
            .is_some_and(|size| size > MAX_BODY_BYTES as u64)
        {
            return Err(crate::Error::Upstream);
        }
        let mut body = BytesMut::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| crate::Error::Upstream)? {
            if chunk.len() > MAX_BODY_BYTES - body.len() {
                return Err(crate::Error::Upstream);
            }
            body.extend_from_slice(&chunk);
        }
        Ok(SubscriptionResponse {
            status: response.status(),
            headers: response.headers().clone(),
            body: body.freeze(),
        })
    }
}

impl Representation {
    pub fn from_headers(headers: &HeaderMap) -> Self {
        let mut forwarded = HeaderMap::new();
        for name in [ACCEPT, USER_AGENT] {
            for value in headers.get_all(&name) {
                forwarded.append(name.clone(), value.clone());
            }
        }
        Self(forwarded)
    }
}

impl SubscriptionResponse {
    pub fn authorizes(&self, digest: &Digest256) -> bool {
        self.status == StatusCode::OK
            && self
                .headers
                .get_all(CONTENT_ENCODING)
                .iter()
                .all(|encoding| encoding.as_bytes().eq_ignore_ascii_case(b"identity"))
            && subscription_digest(&self.body) == *digest
    }

    pub fn remove_hop_headers(&mut self) {
        let named_headers: Vec<_> = self
            .headers
            .get_all("connection")
            .iter()
            .filter_map(|value| value.to_str().ok())
            .flat_map(|value| value.split(','))
            .filter_map(|name| HeaderName::from_bytes(name.trim().as_bytes()).ok())
            .collect();
        for name in named_headers {
            self.headers.remove(name);
        }
        for name in [
            "connection",
            "keep-alive",
            "proxy-authenticate",
            "proxy-authorization",
            "proxy-connection",
            "te",
            "trailer",
            "transfer-encoding",
            "upgrade",
            "fracture-capabilities",
        ] {
            self.headers.remove(name);
        }
    }
}

impl Tickets {
    pub fn new(key: &[u8], ttl_secs: u64) -> Result<Self, crate::Error> {
        if key.len() != 32 {
            return Err(crate::Error::TicketKey);
        }
        let signer = Hmac::new_from_slice(key).map_err(|_| crate::Error::TicketKey)?;
        Ok(Self {
            tickets: Mutex::new(HashMap::new()),
            signer,
            ttl: Duration::from_secs(ttl_secs),
        })
    }

    pub async fn issue(
        &self,
        subscription: &crate::inventory::Subscription,
        representation: Representation,
    ) -> Option<String> {
        let now = Instant::now();
        let mut tickets = self.tickets.lock().await;
        tickets.retain(|_, ticket| ticket.deadline > now);
        if tickets.len() >= MAX_TICKETS {
            return None;
        }
        let mut signer = self.signer.clone();
        signer.update(Uuid::new_v4().as_bytes());
        let token: String = signer
            .finalize()
            .into_bytes()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        tickets.insert(
            token.clone(),
            Ticket {
                target: subscription.target.clone(),
                subscriber_id: subscription.subscriber_id.clone(),
                revision: subscription.snapshot.revision,
                digest: subscription.snapshot.subscription_digest.clone(),
                representation,
                deadline: now + self.ttl,
            },
        );
        Some(token)
    }

    pub async fn get(&self, token: &str) -> TicketLookup {
        let mut tickets = self.tickets.lock().await;
        match tickets.get(token) {
            None => TicketLookup::Missing,
            Some(ticket) if ticket.deadline <= Instant::now() => {
                tickets.remove(token);
                TicketLookup::Expired
            }
            Some(ticket) => TicketLookup::Present(ticket.clone()),
        }
    }
}
