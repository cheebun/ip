mod cloudflare;
pub mod proxy_protocol;
pub mod trust;

use std::net::SocketAddr;

use axum::{
    Router,
    extract::ConnectInfo,
    http::header::{CACHE_CONTROL, CONTENT_TYPE},
    response::IntoResponse,
    routing::get,
};

pub fn router() -> Router {
    Router::new()
        .route("/", get(client_ip))
        .route("/healthz", get(|| async { "ok\n" }))
}

// shortcut: TCP peer only, no proxy headers; Task 5 replaces this with full resolution.
async fn client_ip(ConnectInfo(peer): ConnectInfo<SocketAddr>) -> impl IntoResponse {
    (
        [
            (CONTENT_TYPE, "text/plain; charset=utf-8"),
            (CACHE_CONTROL, "no-store"),
        ],
        format!("{}\n", peer.ip().to_canonical()),
    )
}
