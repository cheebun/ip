pub mod client_ip;
mod cloudflare;
pub mod proxy_protocol;
pub mod trust;

use std::sync::Arc;

use axum::{
    Router,
    extract::{ConnectInfo, State},
    http::{
        HeaderMap, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    },
    response::IntoResponse,
    routing::get,
};

use client_ip::Conn;
use trust::Trust;

/// Accepts `Trust` or the `Arc<Trust>` shared with `ProxyListener`.
pub fn router(trust: impl Into<Arc<Trust>>) -> Router {
    Router::new()
        .route("/", get(root))
        .route("/healthz", get(|| async { "ok\n" }))
        .with_state(trust.into())
}

async fn root(
    State(trust): State<Arc<Trust>>,
    ConnectInfo(conn): ConnectInfo<Conn>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let (status, body) = match client_ip::client_ip(&conn, &headers, &trust) {
        Some(ip) => (StatusCode::OK, format!("{ip}\n")),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            "unable to determine client ip\n".to_owned(),
        ),
    };
    (
        status,
        [
            (CONTENT_TYPE, "text/plain; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        body,
    )
}
