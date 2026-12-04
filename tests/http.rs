use std::net::SocketAddr;

use axum::{
    Router,
    body::Body,
    extract::connect_info::MockConnectInfo,
    http::{Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use tower::ServiceExt;

const V4_PEER: &str = "203.0.113.7:4000";

async fn send(
    peer: &str,
    method: Method,
    uri: &str,
) -> (StatusCode, axum::http::HeaderMap, String) {
    let peer: SocketAddr = peer.parse().unwrap();
    let app: Router = ip::router().layer(MockConnectInfo(peer));
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .body(Body::empty())
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    let status = res.status();
    let headers = res.headers().clone();
    let body = res.into_body().collect().await.unwrap().to_bytes();
    (status, headers, String::from_utf8(body.to_vec()).unwrap())
}

#[tokio::test]
async fn get_root_returns_peer_ip_with_headers() {
    let (status, headers, body) = send(V4_PEER, Method::GET, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "203.0.113.7\n");
    assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
    assert_eq!(headers["cache-control"], "no-store");
}

#[tokio::test]
async fn ipv4_mapped_peer_is_canonicalised() {
    let (_, _, body) = send("[::ffff:203.0.113.7]:4000", Method::GET, "/").await;
    assert_eq!(body, "203.0.113.7\n");
}

#[tokio::test]
async fn ipv6_peer() {
    let (_, _, body) = send("[2001:db8::1]:4000", Method::GET, "/").await;
    assert_eq!(body, "2001:db8::1\n");
}

#[tokio::test]
async fn head_root_has_empty_body() {
    let (status, _, body) = send(V4_PEER, Method::HEAD, "/").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "");
}

#[tokio::test]
async fn healthz() {
    let (status, _, body) = send(V4_PEER, Method::GET, "/healthz").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "ok\n");
}

#[tokio::test]
async fn unknown_path_is_404() {
    let (status, _, _) = send(V4_PEER, Method::GET, "/nope").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn post_root_is_405() {
    let (status, _, _) = send(V4_PEER, Method::POST, "/").await;
    assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
}
