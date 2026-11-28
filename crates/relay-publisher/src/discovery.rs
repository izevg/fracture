use crate::authority::{Representation, SubscriptionResponse, TicketLookup, Tickets, Upstream};
use crate::inventory::{unix_seconds, Config, Subscription};
use crate::Error;
use bytes::Bytes;
use http_body_util::Full;
use hyper::body::{Body, Incoming};
use hyper::header::{HeaderValue, ALLOW, CACHE_CONTROL, CONTENT_TYPE, VARY};
use hyper::{Method, Request, Response, StatusCode};
use proxy_core::relay::FRACTURE_DISCOVERY_VERSION;
use std::collections::HashMap;
use std::convert::Infallible;

const CAPABILITIES_PATH: &str = "/_fracture/v1/capabilities/";
const DISCOVERY: &str = "fracture-discovery";
const CAPABILITIES: &str = "fracture-capabilities";

pub struct Publisher {
    subscriptions: HashMap<String, Subscription>,
    upstream: Upstream,
    tickets: Tickets,
}

impl Publisher {
    pub fn new(config: Config, ticket_key: &[u8]) -> Result<Self, Error> {
        Ok(Self {
            upstream: Upstream::new(config.upstream, &config.origin_host)?,
            tickets: Tickets::new(ticket_key, config.ticket_ttl_secs)?,
            subscriptions: config.into_subscriptions()?,
        })
    }

    pub async fn handle(
        &self,
        request: Request<Incoming>,
    ) -> Result<Response<Full<Bytes>>, Infallible> {
        Ok(self.dispatch(request).await)
    }

    async fn dispatch(&self, request: Request<Incoming>) -> Response<Full<Bytes>> {
        if request.method() != Method::GET {
            let mut response = error_response(StatusCode::METHOD_NOT_ALLOWED);
            response
                .headers_mut()
                .insert(ALLOW, HeaderValue::from_static("GET"));
            return response;
        }
        if !request.body().is_end_stream() {
            return error_response(StatusCode::BAD_REQUEST);
        }
        let uri = request.uri();
        if uri.authority().is_some() || uri.scheme().is_some() {
            return error_response(StatusCode::NOT_FOUND);
        }
        let Some(target) = uri.path_and_query() else {
            return error_response(StatusCode::NOT_FOUND);
        };
        if let Some(token) = target.as_str().strip_prefix(CAPABILITIES_PATH) {
            return self.get_capabilities(token).await;
        }
        match self.subscriptions.get(target.as_str()) {
            Some(subscription) => self.get_subscription(subscription, &request).await,
            None => error_response(StatusCode::NOT_FOUND),
        }
    }

    async fn get_subscription(
        &self,
        subscription: &Subscription,
        request: &Request<Incoming>,
    ) -> Response<Full<Bytes>> {
        let representation = Representation::from_headers(request.headers());
        let Ok(mut upstream) = self
            .upstream
            .fetch(&subscription.target, &representation)
            .await
        else {
            return error_response(StatusCode::BAD_GATEWAY);
        };
        upstream.remove_hop_headers();
        let mut discovery_values = request.headers().get_all(DISCOVERY).iter();
        let discovery = discovery_values
            .next()
            .is_some_and(|value| value == FRACTURE_DISCOVERY_VERSION)
            && discovery_values.next().is_none();
        if !discovery {
            return subscription_response(upstream);
        }
        if matches!(upstream.status, StatusCode::NOT_FOUND | StatusCode::GONE) {
            return error_response(StatusCode::FORBIDDEN);
        }
        let relative_path = if subscription.is_current(unix_seconds())
            && upstream.authorizes(&subscription.snapshot.subscription_digest)
        {
            self.tickets
                .issue(subscription, representation)
                .await
                .and_then(|token| {
                    HeaderValue::from_str(&format!("{CAPABILITIES_PATH}{token}")).ok()
                })
        } else {
            None
        };
        let mut response = subscription_response(upstream);
        private(&mut response);
        response
            .headers_mut()
            .append(VARY, HeaderValue::from_static("Fracture-Discovery"));
        if let Some(path) = relative_path {
            response.headers_mut().insert(CAPABILITIES, path);
        }
        response
    }

    async fn get_capabilities(&self, token: &str) -> Response<Full<Bytes>> {
        if token.len() != 64
            || !token
                .bytes()
                .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
        {
            return error_response(StatusCode::NOT_FOUND);
        }
        let ticket = match self.tickets.get(token).await {
            TicketLookup::Missing | TicketLookup::Expired => {
                return error_response(StatusCode::GONE)
            }
            TicketLookup::Present(ticket) => ticket,
        };
        let Some(subscription) = self.subscriptions.get(&ticket.target) else {
            return error_response(StatusCode::FORBIDDEN);
        };
        if subscription.subscriber_id != ticket.subscriber_id {
            return error_response(StatusCode::FORBIDDEN);
        }
        if !subscription.is_current(unix_seconds()) {
            return error_response(StatusCode::GONE);
        }
        let Ok(upstream) = self
            .upstream
            .fetch(&ticket.target, &ticket.representation)
            .await
        else {
            return error_response(StatusCode::BAD_GATEWAY);
        };
        match upstream.status {
            StatusCode::UNAUTHORIZED => return error_response(StatusCode::UNAUTHORIZED),
            StatusCode::FORBIDDEN | StatusCode::NOT_FOUND | StatusCode::GONE => {
                return error_response(StatusCode::FORBIDDEN)
            }
            StatusCode::OK => {}
            _ => return error_response(StatusCode::BAD_GATEWAY),
        }
        if !ticket.is_current() || !subscription.is_current(unix_seconds()) {
            return error_response(StatusCode::GONE);
        }
        if subscription.snapshot.revision != ticket.revision
            || subscription.snapshot.subscription_digest != ticket.digest
            || !upstream.authorizes(&ticket.digest)
        {
            return error_response(StatusCode::CONFLICT);
        }
        match subscription.manifest(&upstream.body) {
            Ok(body) => {
                let mut response = Response::new(Full::new(body.into()));
                private(&mut response);
                response
                    .headers_mut()
                    .insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
                response
            }
            Err(_) => error_response(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }
}

fn subscription_response(upstream: SubscriptionResponse) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(upstream.body));
    *response.status_mut() = upstream.status;
    *response.headers_mut() = upstream.headers;
    response
}

fn private(response: &mut Response<Full<Bytes>>) {
    response
        .headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
}

fn error_response(status: StatusCode) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    private(&mut response);
    response
}
