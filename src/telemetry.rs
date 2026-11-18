//! Structured logs to stdout and Prometheus metrics on their own port.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::extract::ConnectInfo;
use axum::http::{Request, Response};
use axum::routing::get;
use metrics_exporter_prometheus::{Matcher, PrometheusBuilder, PrometheusHandle};
use tracing::Span;
use tracing_subscriber::EnvFilter;

use crate::config::IpNet;

/// JSON lines on stdout. The platform decides where they go.
pub fn init_logging() {
    tracing_subscriber::fmt()
        .json()
        .flatten_event(true)
        .with_current_span(true)
        .with_span_list(false)
        .with_env_filter(EnvFilter::try_from_env("LOG_LEVEL").unwrap_or_else(|_| EnvFilter::new("info")))
        .init();
}

pub fn init_metrics() -> PrometheusHandle {
    PrometheusBuilder::new()
        .set_buckets_for_metric(
            Matcher::Full("http_request_duration_seconds".into()),
            &[0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0],
        )
        .expect("bucket list is not empty")
        .install_recorder()
        .expect("the metrics recorder is installed once at startup")
}

pub fn metrics_router(handle: PrometheusHandle) -> Router {
    Router::new().route("/metrics", get(move || std::future::ready(handle.render())))
}

/// Builds the span for each request. Only the path is logged, never the
/// query string, which can carry sign-in codes.
pub fn make_span(trusted_proxies: Vec<IpNet>) -> impl Fn(&Request<Body>) -> Span + Clone {
    move |request: &Request<Body>| {
        let request_id = request.headers().get("x-request-id").and_then(|v| v.to_str().ok()).unwrap_or_default();
        let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|info| info.0.ip());
        let client_ip =
            client_ip(peer, request.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok()), &trusted_proxies);
        tracing::info_span!(
            "request",
            request_id,
            method = %request.method(),
            path = request.uri().path(),
            client_ip = client_ip.map(|ip| ip.to_string()).unwrap_or_default(),
        )
    }
}

pub fn on_response(response: &Response<Body>, latency: Duration, _span: &Span) {
    tracing::info!(status = response.status().as_u16(), latency_ms = latency.as_millis() as u64, "request finished");
}

/// The address of the real client: the peer, unless the peer is a trusted
/// proxy, in which case the right-most untrusted address it forwarded.
pub fn client_ip(peer: Option<IpAddr>, forwarded_for: Option<&str>, trusted_proxies: &[IpNet]) -> Option<IpAddr> {
    let peer = peer?;
    let trusted = |ip: IpAddr| trusted_proxies.iter().any(|net| net.contains(ip));
    if !trusted(peer) {
        return Some(peer);
    }
    let mut client = peer;
    for hop in forwarded_for.unwrap_or_default().rsplit(',').map(str::trim) {
        let Ok(ip) = hop.parse::<IpAddr>() else {
            break;
        };
        client = ip;
        if !trusted(ip) {
            break;
        }
    }
    Some(client)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_ip_only_trusts_configured_proxies() {
        let proxies: Vec<IpNet> = vec!["10.0.0.0/8".parse().unwrap()];
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();

        assert_eq!(client_ip(Some(ip("203.0.113.9")), Some("1.2.3.4"), &proxies), Some(ip("203.0.113.9")));
        assert_eq!(client_ip(Some(ip("10.0.0.2")), Some("1.2.3.4"), &proxies), Some(ip("1.2.3.4")));
        assert_eq!(client_ip(Some(ip("10.0.0.2")), Some("6.6.6.6, 1.2.3.4, 10.0.0.3"), &proxies), Some(ip("1.2.3.4")));
        assert_eq!(client_ip(Some(ip("10.0.0.2")), None, &proxies), Some(ip("10.0.0.2")));
        assert_eq!(client_ip(None, Some("1.2.3.4"), &proxies), None);
    }
}
