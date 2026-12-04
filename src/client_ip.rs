use std::net::{IpAddr, Ipv6Addr, SocketAddr};

use axum::{
    extract::connect_info::Connected,
    http::{HeaderMap, HeaderValue},
    serve::IncomingStream,
};
use tokio::net::TcpListener;

use crate::trust::Trust;

/// Connection context: TCP peer plus the source from an accepted PROXY protocol header.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Conn {
    pub peer: IpAddr,
    pub proxied: Option<IpAddr>,
}

impl Connected<IncomingStream<'_, TcpListener>> for Conn {
    fn connect_info(stream: IncomingStream<'_, TcpListener>) -> Self {
        Conn {
            peer: stream.remote_addr().ip(),
            proxied: None,
        }
    }
}

/// Walks the hops right to left as specified in SPEC "Client IP resolution"; `None` → 500.
pub fn client_ip(conn: &Conn, headers: &HeaderMap, trust: &Trust) -> Option<IpAddr> {
    let xff = headers.get_all("x-forwarded-for");
    let real_ip = if xff.iter().next().is_none() {
        headers.get_all("x-real-ip").iter().next_back()
    } else {
        None
    };
    // Lazy iterators: entries left of the client are never parsed.
    let header_hops = xff
        .iter()
        .rev()
        .flat_map(|v| v.as_bytes().rsplit(|&b| b == b','))
        .chain(real_ip.map(HeaderValue::as_bytes))
        .map(parse_entry);
    let hops = std::iter::once(Some(conn.peer))
        .chain(conn.proxied.map(Some))
        .chain(header_hops);

    let mut last = conn.peer.to_canonical();
    for hop in hops {
        last = hop?.to_canonical();
        if !trust.contains(last) {
            return Some(last);
        }
    }
    if trust.is_cloudflare(last)
        && let Some(cf) = headers
            .get_all("cf-connecting-ip")
            .iter()
            .next_back()
            .and_then(|v| parse_entry(v.as_bytes()))
    {
        return Some(cf.to_canonical());
    }
    Some(last)
}

/// Parses one trimmed entry: `ip`, `ipv4:port`, `[ipv6]` or `[ipv6]:port`.
fn parse_entry(raw: &[u8]) -> Option<IpAddr> {
    let s = std::str::from_utf8(raw).ok()?.trim();
    s.parse()
        .ok()
        .or_else(|| s.parse::<SocketAddr>().ok().map(|a| a.ip()))
        .or_else(|| {
            let inner = s.strip_prefix('[')?.strip_suffix(']')?;
            inner.parse::<Ipv6Addr>().ok().map(IpAddr::V6)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const CF: &str = "162.158.1.1";

    /// (name, peer, proxied, headers, expected client)
    type Case<'a> = (
        &'a str,
        &'a str,
        Option<&'a str>,
        &'a [(&'a str, &'a str)],
        Option<&'a str>,
    );

    fn ip(s: &str) -> IpAddr {
        s.parse().unwrap()
    }

    fn run(
        peer: &str,
        proxied: Option<&str>,
        headers: &[(&str, &str)],
        trust: &Trust,
    ) -> Option<IpAddr> {
        let mut map = HeaderMap::new();
        for &(k, v) in headers {
            map.append(
                axum::http::HeaderName::from_bytes(k.as_bytes()).unwrap(),
                HeaderValue::from_str(v).unwrap(),
            );
        }
        let conn = Conn {
            peer: ip(peer),
            proxied: proxied.map(ip),
        };
        client_ip(&conn, &map, trust)
    }

    #[test]
    fn topologies() {
        let xff = "x-forwarded-for";
        let real = "x-real-ip";
        let cfh = "cf-connecting-ip";
        let chain = format!("198.51.100.1, 203.0.113.7, {CF}, 10.0.0.2");
        #[rustfmt::skip]
        let cases: &[Case] = &[
            ("direct", "203.0.113.7", None, &[], Some("203.0.113.7")),
            ("direct, spoofed xff", "203.0.113.7", None, &[(xff, "1.2.3.4")], Some("203.0.113.7")),
            ("direct, spoofed x-real-ip", "203.0.113.7", None, &[(real, "1.2.3.4")], Some("203.0.113.7")),
            ("direct, spoofed cf header", "203.0.113.7", None, &[(cfh, "1.2.3.4")], Some("203.0.113.7")),
            ("one private proxy", "10.0.0.2", None, &[(xff, "203.0.113.7")], Some("203.0.113.7")),
            ("cloudflare to origin", CF, None, &[(xff, "203.0.113.7")], Some("203.0.113.7")),
            ("cf, haproxy, envoy chain", "10.0.0.3", None, &[(xff, &chain)], Some("203.0.113.7")),
            ("nginx overwrote xff with cf", "10.0.0.2", None, &[(xff, CF), (cfh, "203.0.113.7")], Some("203.0.113.7")),
            ("cf header without cf hop", "10.0.0.2", None, &[(xff, "10.0.0.9"), (cfh, "203.0.113.7")], Some("10.0.0.9")),
            ("x-real-ip without xff", "10.0.0.2", None, &[(real, "203.0.113.7")], Some("203.0.113.7")),
            ("x-real-ip ignored with xff", "10.0.0.2", None, &[(real, "198.51.100.1"), (xff, "203.0.113.7")], Some("203.0.113.7")),
            ("last x-real-ip wins", "10.0.0.2", None, &[(real, "198.51.100.1"), (real, "203.0.113.7")], Some("203.0.113.7")),
            ("x-real-ip is a single value", "10.0.0.2", None, &[(real, "198.51.100.1, 203.0.113.7")], None),
            ("multiple xff headers", "10.0.0.2", None, &[(xff, "198.51.100.1"), (xff, "203.0.113.7, 10.0.0.2")], Some("203.0.113.7")),
            ("multiple xff headers, all trusted", "10.0.0.2", None, &[(xff, "198.51.100.1"), (xff, "10.0.0.5, 10.0.0.2")], Some("198.51.100.1")),
            ("whitespace", "10.0.0.2", None, &[(xff, "  203.0.113.7 \t,  10.0.0.5  ")], Some("203.0.113.7")),
            ("ipv4 with port", "10.0.0.2", None, &[(xff, "203.0.113.7:5555")], Some("203.0.113.7")),
            ("bracketed ipv6 with port", "10.0.0.2", None, &[(xff, "[2001:db8::7]:443")], Some("2001:db8::7")),
            ("bracketed ipv6", "10.0.0.2", None, &[(xff, "[2001:db8::7]")], Some("2001:db8::7")),
            ("bare ipv6", "10.0.0.2", None, &[(xff, "2001:db8::7")], Some("2001:db8::7")),
            ("unknown at client position", "10.0.0.2", None, &[(xff, "unknown")], None),
            ("garbage at client position", "10.0.0.2", None, &[(xff, "1.2.3.4.5")], None),
            ("empty entry at client position", "10.0.0.2", None, &[(xff, "203.0.113.7,")], None),
            ("unbalanced bracket", "10.0.0.2", None, &[(xff, "[2001:db8::7")], None),
            ("ipv6 port without brackets", "10.0.0.2", None, &[(xff, "2001:db8::7:443")], Some("2001:db8::7:443")),
            ("garbage left of client ignored", "10.0.0.2", None, &[(xff, "garbage, unknown, 203.0.113.7")], Some("203.0.113.7")),
            ("all trusted, no headers", "192.168.1.5", None, &[], Some("192.168.1.5")),
            ("all trusted chain returns leftmost", "10.0.0.2", None, &[(xff, "192.168.1.5, 10.0.0.3")], Some("192.168.1.5")),
            ("mapped peer", "::ffff:203.0.113.7", None, &[], Some("203.0.113.7")),
            ("mapped xff entry", "10.0.0.2", None, &[(xff, "::ffff:203.0.113.7")], Some("203.0.113.7")),
            ("mapped trusted peer", "::ffff:10.0.0.2", None, &[(xff, "203.0.113.7")], Some("203.0.113.7")),
            ("proxied behind trusted peer", "10.0.0.2", Some("203.0.113.7"), &[(xff, "1.2.3.4")], Some("203.0.113.7")),
            ("proxied from untrusted peer ignored", "198.51.100.1", Some("203.0.113.7"), &[], Some("198.51.100.1")),
            ("trusted proxied, then xff", "10.0.0.2", Some("10.0.0.3"), &[(xff, "203.0.113.7")], Some("203.0.113.7")),
            ("ipv6 output compressed", "2001:0db8:0000:0000:0000:0000:0000:0001", None, &[], Some("2001:db8::1")),
            ("cf header used after cf hop", CF, None, &[(cfh, "203.0.113.7")], Some("203.0.113.7")),
            ("cf header garbage falls back to last", CF, None, &[(cfh, "nope")], Some(CF)),
            ("cf header used canonicalised", CF, None, &[(cfh, "::ffff:203.0.113.7")], Some("203.0.113.7")),
        ];
        let trust = Trust::parse(None).unwrap();
        for &(name, peer, proxied, headers, want) in cases {
            let got = run(peer, proxied, headers, &trust);
            assert_eq!(got, want.map(ip), "{name}");
            if let Some(got) = got {
                assert_eq!(got.to_string(), want.unwrap_or_default(), "{name}: display");
            }
        }
    }

    #[test]
    fn empty_trust_list_returns_peer() {
        for trust in [Trust::none(), Trust::parse(Some("")).unwrap()] {
            let got = run(
                "127.0.0.1",
                Some("10.0.0.3"),
                &[
                    ("x-forwarded-for", "203.0.113.9"),
                    ("cf-connecting-ip", "1.2.3.4"),
                ],
                &trust,
            );
            assert_eq!(got, Some(ip("127.0.0.1")));
        }
    }

    #[test]
    fn non_utf8_header_at_client_position_is_none_but_ignored_on_the_left() {
        let trust = Trust::parse(None).unwrap();
        let conn = Conn {
            peer: ip("10.0.0.2"),
            proxied: None,
        };
        let bad = HeaderValue::from_bytes(b"\xff\xfe").unwrap();
        let mut map = HeaderMap::new();
        map.append("x-forwarded-for", bad.clone());
        assert_eq!(client_ip(&conn, &map, &trust), None);
        map.append("x-forwarded-for", HeaderValue::from_static("203.0.113.7"));
        assert_eq!(client_ip(&conn, &map, &trust), Some(ip("203.0.113.7")));
    }

    #[test]
    fn parse_entry_forms() {
        for (raw, want) in [
            ("1.2.3.4", Some("1.2.3.4")),
            ("1.2.3.4:80", Some("1.2.3.4")),
            ("2001:db8::1", Some("2001:db8::1")),
            ("[2001:db8::1]", Some("2001:db8::1")),
            ("[2001:db8::1]:443", Some("2001:db8::1")),
            (" 1.2.3.4 ", Some("1.2.3.4")),
            ("", None),
            ("unknown", None),
            ("1.2.3.4:", None),
            ("1.2.3.4:99999", None),
            ("[1.2.3.4]", None),
            ("[2001:db8::1]:", None),
            ("_hidden", None),
        ] {
            assert_eq!(parse_entry(raw.as_bytes()), want.map(ip), "{raw:?}");
        }
    }
}
