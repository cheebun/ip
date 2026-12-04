use std::{
    future::Future,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant},
};

use ip::{client_ip::Conn, proxy_protocol::ProxyListener, trust::Trust};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    time::{sleep, timeout},
};

const HEADER_TIMEOUT: Duration = Duration::from_millis(300);
const IDLE_TIMEOUT: Duration = Duration::from_millis(300);
const GET: &[u8] = b"GET / HTTP/1.0\r\n\r\n";
const V1: &[u8] = b"PROXY TCP4 203.0.113.7 127.0.0.1 1234 80\r\n";

/// Fails the test instead of hanging it.
async fn within(f: impl Future<Output = ()>) {
    timeout(Duration::from_secs(5), f)
        .await
        .expect("test timed out");
}

async fn start(trust: Trust) -> SocketAddr {
    let tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = tcp.local_addr().unwrap();
    let trust = Arc::new(trust);
    let listener = ProxyListener::new(tcp, trust.clone(), HEADER_TIMEOUT, IDLE_TIMEOUT).unwrap();
    let app = ip::router(trust).into_make_service_with_connect_info::<Conn>();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    addr
}

/// Writes `parts` with a 50 ms gap between them, then returns everything read until EOF or
/// reset (hyper resets after an error response when request bytes are left unread).
async fn exchange(addr: SocketAddr, parts: &[&[u8]]) -> String {
    let mut s = TcpStream::connect(addr).await.unwrap();
    for (i, part) in parts.iter().enumerate() {
        if i > 0 {
            sleep(Duration::from_millis(50)).await;
        }
        s.write_all(part).await.unwrap();
    }
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    String::from_utf8_lossy(&out).into_owned()
}

/// (status line, body)
async fn request(addr: SocketAddr, parts: &[&[u8]]) -> (String, String) {
    let raw = exchange(addr, parts).await;
    let (head, body) = raw.split_once("\r\n\r\n").expect("http response");
    let status = head.lines().next().unwrap_or_default().to_owned();
    (status, body.trim().to_owned())
}

async fn body(addr: SocketAddr, parts: &[&[u8]]) -> String {
    let (status, body) = request(addr, parts).await;
    assert!(status.contains(" 200 "), "status {status:?}, body {body:?}");
    body
}

fn trusted() -> Trust {
    Trust::parse(None).unwrap()
}

#[tokio::test]
async fn v1_from_trusted_peer_sets_client() {
    within(async {
        let addr = start(trusted()).await;
        let req = [V1, GET].concat();
        assert_eq!(body(addr, &[&req]).await, "203.0.113.7");
    })
    .await;
}

#[tokio::test]
async fn v2_tcp6_from_trusted_peer_sets_client() {
    within(async {
        let addr = start(trusted()).await;
        let src: std::net::Ipv6Addr = "2001:db8::7".parse().unwrap();
        let dst = std::net::Ipv6Addr::LOCALHOST;
        let mut req = b"\r\n\r\n\0\r\nQUIT\n\x21\x21\x00\x24".to_vec();
        req.extend_from_slice(&src.octets());
        req.extend_from_slice(&dst.octets());
        req.extend_from_slice(&[0x04, 0xd2, 0x00, 0x50]);
        req.extend_from_slice(GET);
        assert_eq!(body(addr, &[&req]).await, "2001:db8::7");
    })
    .await;
}

#[tokio::test]
async fn header_split_across_writes() {
    within(async {
        let addr = start(trusted()).await;
        let (a, b) = V1.split_at(15);
        assert_eq!(body(addr, &[a, b, GET]).await, "203.0.113.7");
    })
    .await;
}

#[tokio::test]
async fn plain_http_from_trusted_peer() {
    within(async {
        let addr = start(trusted()).await;
        assert_eq!(body(addr, &[GET]).await, "127.0.0.1");
    })
    .await;
}

#[tokio::test]
async fn proxy_header_from_untrusted_peer_is_bad_request() {
    within(async {
        let addr = start(Trust::none()).await;
        let req = [V1, GET].concat();
        let raw = exchange(addr, &[&req]).await;
        assert!(raw.starts_with("HTTP/1.1 400 "), "{raw:?}");
        assert!(!raw.contains("203.0.113.7"), "{raw:?}");
    })
    .await;
}

#[tokio::test]
async fn unknown_family_uses_peer() {
    within(async {
        let addr = start(trusted()).await;
        let req = [b"PROXY UNKNOWN\r\n", GET].concat();
        assert_eq!(body(addr, &[&req]).await, "127.0.0.1");
    })
    .await;
}

#[tokio::test]
async fn invalid_header_closes_without_response() {
    within(async {
        let addr = start(trusted()).await;
        let req = [b"PROXY TCP4 nope\r\n", GET].concat();
        assert_eq!(exchange(addr, &[&req]).await, "");
    })
    .await;
}

#[tokio::test]
async fn silent_connection_does_not_block_others() {
    within(async {
        let addr = start(trusted()).await;
        let _silent = TcpStream::connect(addr).await.unwrap();
        sleep(Duration::from_millis(20)).await;
        let t = Instant::now();
        assert_eq!(body(addr, &[GET]).await, "127.0.0.1");
        assert!(
            t.elapsed() < Duration::from_millis(200),
            "{:?}",
            t.elapsed()
        );
    })
    .await;
}

#[tokio::test]
async fn silent_connection_closed_after_header_timeout() {
    within(async {
        let addr = start(trusted()).await;
        let mut silent = TcpStream::connect(addr).await.unwrap();
        let t = Instant::now();
        let mut buf = [0u8; 16];
        let n = silent.read(&mut buf).await.unwrap_or(0);
        let elapsed = t.elapsed();
        assert_eq!(n, 0);
        assert!(
            elapsed >= HEADER_TIMEOUT - Duration::from_millis(50),
            "{elapsed:?}"
        );
        assert!(
            elapsed < HEADER_TIMEOUT + Duration::from_secs(1),
            "{elapsed:?}"
        );
    })
    .await;
}

#[tokio::test]
async fn proxied_address_joins_forwarded_chain() {
    within(async {
        let addr = start(trusted()).await;
        let req = [
            b"PROXY TCP4 10.0.0.9 127.0.0.1 1234 80\r\n".as_slice(),
            b"GET / HTTP/1.0\r\nX-Forwarded-For: 203.0.113.7\r\n\r\n",
        ]
        .concat();
        assert_eq!(body(addr, &[&req]).await, "203.0.113.7");
    })
    .await;
}

/// Sends a request head without the final CRLF and returns how long until the server closes.
async fn half_sent_request_closed(trust: Trust) {
    let addr = start(trust).await;
    let mut s = TcpStream::connect(addr).await.unwrap();
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n").await.unwrap();
    let t = Instant::now();
    let mut out = Vec::new();
    let _ = s.read_to_end(&mut out).await;
    let elapsed = t.elapsed();
    assert!(
        elapsed >= IDLE_TIMEOUT - Duration::from_millis(50),
        "{elapsed:?}"
    );
    assert!(
        elapsed < IDLE_TIMEOUT + Duration::from_secs(1),
        "{elapsed:?}"
    );
}

#[tokio::test]
async fn half_sent_request_from_untrusted_peer_closed_after_idle_timeout() {
    within(half_sent_request_closed(Trust::none())).await;
}

#[tokio::test]
async fn half_sent_request_from_trusted_peer_closed_after_idle_timeout() {
    within(half_sent_request_closed(trusted())).await;
}

#[tokio::test]
async fn keep_alive_requests_reset_idle_timeout() {
    within(async {
        let addr = start(trusted()).await;
        let mut s = TcpStream::connect(addr).await.unwrap();
        // Three gaps just under the idle timeout: together well over it.
        for i in 0..3 {
            if i > 0 {
                sleep(IDLE_TIMEOUT * 2 / 3).await;
            }
            s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
                .await
                .unwrap();
            let mut out = Vec::new();
            while !out.ends_with(b"127.0.0.1\n") {
                let mut buf = [0u8; 512];
                let n = s.read(&mut buf).await.unwrap();
                assert!(
                    n > 0,
                    "request {i}: closed after {:?}",
                    String::from_utf8_lossy(&out)
                );
                out.extend_from_slice(&buf[..n]);
            }
            assert!(out.starts_with(b"HTTP/1.1 200 "), "request {i}");
        }
    })
    .await;
}
