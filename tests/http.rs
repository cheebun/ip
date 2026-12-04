use std::net::IpAddr;

use axum::{
    Router,
    body::Body,
    extract::connect_info::MockConnectInfo,
    http::{Method, Request, StatusCode},
};
use http_body_util::BodyExt;
use ip::{client_ip::Conn, trust::Trust};
use tower::ServiceExt;

const V4_PEER: &str = "203.0.113.7";

async fn send(
    peer: &str,
    method: Method,
    uri: &str,
) -> (StatusCode, axum::http::HeaderMap, String) {
    send_with(peer, method, uri, &[]).await
}

async fn send_with(
    peer: &str,
    method: Method,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, axum::http::HeaderMap, String) {
    let peer: IpAddr = peer.parse().unwrap();
    let conn = Conn {
        peer,
        proxied: None,
    };
    let app: Router = ip::router(Trust::parse(None).unwrap()).layer(MockConnectInfo(conn));
    let mut req = Request::builder().method(method).uri(uri);
    for &(k, v) in headers {
        req = req.header(k, v);
    }
    let req = req.body(Body::empty()).unwrap();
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
    let (_, _, body) = send("::ffff:203.0.113.7", Method::GET, "/").await;
    assert_eq!(body, "203.0.113.7\n");
}

#[tokio::test]
async fn ipv6_peer() {
    let (_, _, body) = send("2001:db8::1", Method::GET, "/").await;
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

#[tokio::test]
async fn unresolvable_client_is_500_without_echo() {
    let (status, headers, body) = send_with(
        "10.0.0.2",
        Method::GET,
        "/",
        &[("x-forwarded-for", "<script>garbage")],
    )
    .await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(body, "unable to determine client ip\n");
    assert_eq!(headers["content-type"], "text/plain; charset=utf-8");
    assert_eq!(headers["cache-control"], "no-store");
}

#[tokio::test]
async fn direct_client_spoofed_xff_is_ignored() {
    let (status, _, body) =
        send_with(V4_PEER, Method::GET, "/", &[("x-forwarded-for", "1.2.3.4")]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, "203.0.113.7\n");
}

#[tokio::test]
async fn trusted_proxy_xff_is_used() {
    let (_, _, body) = send_with(
        "10.0.0.2",
        Method::GET,
        "/",
        &[("x-forwarded-for", "2001:db8::7")],
    )
    .await;
    assert_eq!(body, "2001:db8::7\n");
}
