//! PROXY protocol v1/v2 header parsing (pure, no I/O) and the listener that applies it.
//! Byte layouts follow https://www.haproxy.org/download/3.0/doc/proxy-protocol.txt

use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    pin::Pin,
    sync::Arc,
    task::{Context, Poll},
    time::Duration,
};

use axum::{
    extract::connect_info::Connected,
    serve::{IncomingStream, Listener},
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, ReadBuf},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::{Instant, Sleep, sleep, timeout},
};

use crate::{client_ip::Conn, trust::Trust};

#[derive(Debug, PartialEq, Eq)]
pub enum Parsed {
    /// Buffer cannot be a PROXY header; serve as plain HTTP.
    NotProxy,
    /// Prefix matches so far; need more bytes.
    Incomplete,
    /// `len` bytes form the header; `source` is None for LOCAL / UNKNOWN / AF_UNSPEC / AF_UNIX.
    Header { len: usize, source: Option<IpAddr> },
    /// Looks like PROXY but malformed or over the size limit; close the connection.
    Invalid,
}

pub const MAX_V1: usize = 107;
pub const MAX_V2: usize = 4096;

const V1_PREFIX: &[u8] = b"PROXY ";
const V2_SIG: &[u8] = b"\r\n\r\n\0\r\nQUIT\n";

pub fn parse(buf: &[u8]) -> Parsed {
    if buf.starts_with(V1_PREFIX) {
        parse_v1(buf)
    } else if buf.starts_with(V2_SIG) {
        parse_v2(buf)
    } else if V1_PREFIX.starts_with(buf) || V2_SIG.starts_with(buf) {
        Parsed::Incomplete
    } else {
        Parsed::NotProxy
    }
}

fn parse_v1(buf: &[u8]) -> Parsed {
    let window = &buf[..buf.len().min(MAX_V1)];
    let Some(end) = window.windows(2).position(|w| w == b"\r\n") else {
        return if buf.len() < MAX_V1 {
            Parsed::Incomplete
        } else {
            Parsed::Invalid
        };
    };
    match v1_source(&buf[V1_PREFIX.len()..end]) {
        Some(source) => Parsed::Header {
            len: end + 2,
            source,
        },
        None => Parsed::Invalid,
    }
}

/// `None` = malformed; `Some(None)` = UNKNOWN.
fn v1_source(line: &[u8]) -> Option<Option<IpAddr>> {
    // Spec: for UNKNOWN the receiver ignores everything up to CRLF.
    if line == b"UNKNOWN" || line.starts_with(b"UNKNOWN ") {
        return Some(None);
    }
    let fields: Vec<&str> = std::str::from_utf8(line).ok()?.split(' ').collect();
    let [proto, src, dst, sport, dport] = fields[..] else {
        return None;
    };
    let src = match proto {
        "TCP4" => {
            dst.parse::<Ipv4Addr>().ok()?;
            IpAddr::V4(src.parse().ok()?)
        }
        "TCP6" => {
            dst.parse::<Ipv6Addr>().ok()?;
            IpAddr::V6(src.parse().ok()?)
        }
        _ => return None,
    };
    v1_port(sport)?;
    v1_port(dport)?;
    Some(Some(src))
}

/// Plain decimal, no sign, no leading zeros (spec forbids them).
fn v1_port(s: &str) -> Option<u16> {
    let plain = !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !plain || (s.len() > 1 && s.starts_with('0')) {
        return None;
    }
    s.parse().ok()
}

fn parse_v2(buf: &[u8]) -> Parsed {
    let Some(&[ver_cmd, fam, l0, l1]) = buf.get(12..16) else {
        return Parsed::Incomplete;
    };
    let addr_len = usize::from(u16::from_be_bytes([l0, l1]));
    let len = 16 + addr_len;
    let (version, command) = (ver_cmd >> 4, ver_cmd & 0x0F);
    if version != 2 || command > 1 || len > MAX_V2 {
        return Parsed::Invalid;
    }
    let is_proxy = command == 1;
    // PROXY allows UNSPEC, TCP4, TCP6 and UNIX stream; LOCAL ignores the family (spec).
    let min_addr_len = match (is_proxy, fam) {
        (false, _) | (true, 0x00 | 0x31) => 0,
        (true, 0x11) => 12,
        (true, 0x21) => 36,
        _ => return Parsed::Invalid,
    };
    if addr_len < min_addr_len {
        return Parsed::Invalid;
    }
    let Some(addrs) = buf.get(16..len) else {
        return Parsed::Incomplete;
    };
    let source = match (is_proxy, fam) {
        (true, 0x11) => addrs.first_chunk::<4>().map(|a| IpAddr::from(*a)),
        (true, 0x21) => addrs.first_chunk::<16>().map(|a| IpAddr::from(*a)),
        _ => None, // LOCAL, AF_UNSPEC, AF_UNIX: use the real peer
    };
    Parsed::Header { len, source }
}

/// `axum::serve::Listener` fed by a channel, so PROXY detection on one connection never
/// blocks accepting the next one (see SPEC "PROXY protocol").
pub struct ProxyListener {
    rx: mpsc::Receiver<(Stream, Conn)>,
    local: SocketAddr,
}

impl ProxyListener {
    pub fn new(
        tcp: TcpListener,
        trust: Arc<Trust>,
        header_timeout: Duration,
        idle_timeout: Duration,
    ) -> io::Result<Self> {
        let local = tcp.local_addr()?;
        let (tx, rx) = mpsc::channel(256);
        tokio::spawn(accept_loop(tcp, tx, trust, header_timeout, idle_timeout));
        Ok(ProxyListener { rx, local })
    }
}

async fn accept_loop(
    tcp: TcpListener,
    tx: mpsc::Sender<(Stream, Conn)>,
    trust: Arc<Trust>,
    header_timeout: Duration,
    idle_timeout: Duration,
) {
    loop {
        let accepted = tokio::select! {
            r = tcp.accept() => r,
            () = tx.closed() => return, // server gone: release the socket
        };
        let (inner, addr) = match accepted {
            Ok(a) => a,
            Err(e) => {
                // Mirrors axum's TcpListener: per-connection errors are skipped, anything
                // else (e.g. EMFILE) is logged and retried after 1 s to avoid spinning.
                if !matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionRefused
                        | io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::ConnectionReset
                ) {
                    eprintln!("accept error: {e}");
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
                continue;
            }
        };
        let peer = addr.ip().to_canonical();
        if !trust.contains(peer) {
            let plain = Stream::new(Vec::new(), 0, inner, idle_timeout);
            if tx
                .send((
                    plain,
                    Conn {
                        peer,
                        proxied: None,
                    },
                ))
                .await
                .is_err()
            {
                return;
            }
            continue;
        }
        let tx = tx.clone();
        tokio::spawn(async move {
            if let Ok(Some(ready)) =
                timeout(header_timeout, read_header(inner, peer, idle_timeout)).await
            {
                let _ = tx.send(ready).await;
            }
        });
    }
}

/// `None` → drop the connection (EOF, read error or invalid header).
async fn read_header(
    mut inner: TcpStream,
    peer: IpAddr,
    idle_timeout: Duration,
) -> Option<(Stream, Conn)> {
    // read, not peek: peek returns the same bytes immediately, so waiting for more would spin.
    let mut buf = vec![0; MAX_V2];
    let mut filled = 0;
    loop {
        // An `Incomplete` parse is always shorter than MAX_V2, so this slice is never empty.
        let n = inner.read(&mut buf[filled..]).await.ok()?;
        if n == 0 {
            return None;
        }
        filled += n;
        let (pos, proxied) = match parse(&buf[..filled]) {
            Parsed::Incomplete => continue,
            Parsed::NotProxy => (0, None),
            Parsed::Header { len, source } => (len, source.map(|ip| ip.to_canonical())),
            Parsed::Invalid => return None,
        };
        buf.truncate(filled);
        let stream = Stream::new(buf, pos, inner, idle_timeout);
        return Some((stream, Conn { peer, proxied }));
    }
}

impl Listener for ProxyListener {
    type Io = Stream;
    type Addr = Conn;

    async fn accept(&mut self) -> (Stream, Conn) {
        match self.rx.recv().await {
            Some(ready) => ready,
            // accept must not fail; the sender only goes away with the receiver.
            None => std::future::pending().await,
        }
    }

    fn local_addr(&self) -> io::Result<Conn> {
        Ok(Conn {
            peer: self.local.ip(),
            proxied: None,
        })
    }
}

impl Connected<IncomingStream<'_, ProxyListener>> for Conn {
    fn connect_info(stream: IncomingStream<'_, ProxyListener>) -> Self {
        *stream.remote_addr()
    }
}

/// TCP stream that first replays bytes read past the PROXY header (`head[pos..]`) and fails
/// reads with `TimedOut` once nothing has arrived for `idle` (hyper has no read timeout).
pub struct Stream {
    head: Vec<u8>,
    pos: usize,
    inner: TcpStream,
    idle: Duration,
    deadline: Pin<Box<Sleep>>,
}

impl Stream {
    fn new(head: Vec<u8>, pos: usize, inner: TcpStream, idle: Duration) -> Self {
        // shortcut: a client dripping one byte per interval still holds a connection; upgrade to hyper's header_read_timeout via hyper-util (new dep, owner approval).
        let deadline = Box::pin(sleep(idle));
        Stream {
            head,
            pos,
            inner,
            idle,
            deadline,
        }
    }
}

impl AsyncRead for Stream {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let this = self.get_mut();
        let rest = &this.head[this.pos..];
        if !rest.is_empty() {
            let n = rest.len().min(buf.remaining());
            buf.put_slice(&rest[..n]);
            this.pos += n;
            return Poll::Ready(Ok(()));
        }
        let before = buf.filled().len();
        match Pin::new(&mut this.inner).poll_read(cx, buf) {
            Poll::Pending => match this.deadline.as_mut().poll(cx) {
                Poll::Ready(()) => Poll::Ready(Err(io::ErrorKind::TimedOut.into())),
                Poll::Pending => Poll::Pending,
            },
            Poll::Ready(Ok(())) if buf.filled().len() > before => {
                let next = Instant::now() + this.idle;
                this.deadline.as_mut().reset(next);
                Poll::Ready(Ok(()))
            }
            ready => ready,
        }
    }
}

impl AsyncWrite for Stream {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write(cx, buf)
    }

    fn poll_write_vectored(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[io::IoSlice<'_>],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.get_mut().inner).poll_write_vectored(cx, bufs)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_flush(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_flush(cx)
    }

    fn poll_shutdown(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.get_mut().inner).poll_shutdown(cx)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Parsed::*;

    const SIG: &[u8] = b"\r\n\r\n\0\r\nQUIT\n";

    fn v2(ver_cmd: u8, fam: u8, body: &[u8]) -> Vec<u8> {
        let mut b = SIG.to_vec();
        b.extend([ver_cmd, fam]);
        b.extend((body.len() as u16).to_be_bytes());
        b.extend(body);
        b
    }

    fn inet_body() -> Vec<u8> {
        [[1, 2, 3, 4], [5, 6, 7, 8]]
            .concat()
            .into_iter()
            .chain(1234u16.to_be_bytes())
            .chain(80u16.to_be_bytes())
            .collect()
    }

    fn inet6_body() -> Vec<u8> {
        let src: std::net::Ipv6Addr = "2001:db8::1".parse().unwrap();
        let dst: std::net::Ipv6Addr = "2001:db8::2".parse().unwrap();
        [&src.octets()[..], &dst.octets(), &[0, 1, 0, 2]].concat()
    }

    fn header(len: usize, ip: &str) -> Parsed {
        Header {
            len,
            source: Some(ip.parse().unwrap()),
        }
    }

    #[test]
    fn v1_tcp4_leaves_trailing_bytes() {
        let line = b"PROXY TCP4 1.2.3.4 5.6.7.8 1 65535\r\n";
        let buf = [&line[..], b"GET / HTTP/1.1\r\n"].concat();
        assert_eq!(parse(&buf), header(line.len(), "1.2.3.4"));
    }

    #[test]
    fn v1_tcp6() {
        let line = b"PROXY TCP6 2001:db8::1 ::1 0 443\r\n";
        assert_eq!(parse(line), header(line.len(), "2001:db8::1"));
    }

    #[test]
    fn v1_tcp6_mapped_returned_as_is() {
        let line = b"PROXY TCP6 ::ffff:1.2.3.4 ::1 1 2\r\n";
        assert_eq!(parse(line), header(line.len(), "::ffff:1.2.3.4"));
    }

    #[test]
    fn v1_unknown() {
        assert_eq!(
            parse(b"PROXY UNKNOWN\r\nGET"),
            Header {
                len: 15,
                source: None
            }
        );
        let worst = format!(
            "PROXY UNKNOWN {0} {0} 65535 65535\r\n",
            ["ffff"; 8].join(":")
        );
        assert_eq!(worst.len(), MAX_V1);
        assert_eq!(
            parse(worst.as_bytes()),
            Header {
                len: MAX_V1,
                source: None
            }
        );
    }

    #[test]
    fn v1_incomplete() {
        assert_eq!(parse(b"PROXY TCP4 1.2.3.4 5.6"), Incomplete);
        assert_eq!(parse(b"PROXY TCP4 1.2.3.4 5.6.7.8 1 2\r"), Incomplete);
    }

    #[test]
    fn v1_no_crlf_within_limit() {
        let mut buf = b"PROXY UNKNOWN ".to_vec();
        buf.resize(MAX_V1, b'a');
        assert_eq!(parse(&buf), Invalid);
        // CRLF would end at byte 108: one over the limit.
        buf.truncate(MAX_V1 - 1);
        buf.extend(b"\r\n");
        assert_eq!(parse(&buf), Invalid);
    }

    #[test]
    fn v1_malformed() {
        for line in [
            &b"PROXY TCP4 ::1 ::1 1 2\r\n"[..],
            b"PROXY TCP6 1.2.3.4 5.6.7.8 1 2\r\n",
            b"PROXY TCP4 1.2.3.4 5.6.7.8 1 65536\r\n",
            b"PROXY TCP4 1.2.3.4 5.6.7.8 01 2\r\n",
            b"PROXY TCP4 1.2.3.4 5.6.7.8 +1 2\r\n",
            b"PROXY TCP4 1.2.3.4 5.6.7.8 x 2\r\n",
            b"PROXY TCP4 1.2.3.4  5.6.7.8 1 2\r\n",
            b"PROXY TCP4 1.2.3.4 5.6.7.8 1 2 \r\n",
            b"PROXY TCP4 1.2.3.4 5.6.7.8 1\r\n",
            b"PROXY TCP4 01.2.3.4 5.6.7.8 1 2\r\n",
            b"PROXY UDP4 1.2.3.4 5.6.7.8 1 2\r\n",
            b"PROXY UNKNOWNX\r\n",
            b"PROXY \r\n",
        ] {
            assert_eq!(parse(line), Invalid, "{}", line.escape_ascii());
        }
    }

    #[test]
    fn not_proxy() {
        assert_eq!(parse(b"GET / HTTP/1.1\r\n"), NotProxy);
        assert_eq!(parse(b"POST"), NotProxy);
        assert_eq!(parse(b"PUT"), NotProxy);
        assert_eq!(parse(b"PU"), NotProxy);
        assert_eq!(parse(b"PROXYX"), NotProxy);
        assert_eq!(parse(b"\r\n\r\nGET"), NotProxy);
    }

    #[test]
    fn prefixes_incomplete() {
        assert_eq!(parse(b""), Incomplete);
        assert_eq!(parse(b"PRO"), Incomplete);
        assert_eq!(parse(b"PROXY"), Incomplete);
        assert_eq!(parse(b"PROXY "), Incomplete);
        assert_eq!(parse(&SIG[..5]), Incomplete);
        assert_eq!(parse(SIG), Incomplete);
    }

    #[test]
    fn v2_tcp4_leaves_trailing_bytes() {
        let hdr = v2(0x21, 0x11, &inet_body());
        let buf = [&hdr[..], b"GET / HTTP/1.1\r\n"].concat();
        assert_eq!(parse(&buf), header(28, "1.2.3.4"));
    }

    #[test]
    fn v2_tlvs_counted_in_len() {
        let mut body = inet6_body();
        body.extend([0x04, 0x00, 0x03, b'a', b'b', b'c']); // PP2_TYPE_NOOP
        let hdr = v2(0x21, 0x21, &body);
        let buf = [&hdr[..], b"GET"].concat();
        assert_eq!(parse(&buf), header(16 + 36 + 6, "2001:db8::1"));
    }

    #[test]
    fn v2_no_source() {
        for (ver_cmd, fam, body) in [
            (0x20, 0x00, vec![]),       // LOCAL, as HAProxy health checks send it
            (0x20, 0x11, inet_body()),  // LOCAL ignores addresses
            (0x20, 0x11, vec![]),       // LOCAL with no address block
            (0x20, 0x41, vec![]),       // LOCAL ignores the family byte
            (0x20, 0x22, vec![0; 3]),   // ... even DGRAM with a short block
            (0x21, 0x00, vec![]),       // PROXY + AF_UNSPEC
            (0x21, 0x00, vec![9; 5]),   // AF_UNSPEC with ignored bytes
            (0x21, 0x31, vec![0; 216]), // AF_UNIX
        ] {
            let buf = v2(ver_cmd, fam, &body);
            assert_eq!(
                parse(&buf),
                Header {
                    len: buf.len(),
                    source: None
                },
                "{ver_cmd:#x} {fam:#x}"
            );
        }
    }

    #[test]
    fn v2_truncated() {
        let hdr = v2(0x21, 0x11, &inet_body());
        for n in 1..hdr.len() {
            assert_eq!(parse(&hdr[..n]), Incomplete, "n={n}");
        }
    }

    #[test]
    fn v2_too_long() {
        let max = v2(0x21, 0x11, &vec![0; MAX_V2 - 16]);
        assert_eq!(parse(&max), header(MAX_V2, "0.0.0.0"));
        // Rejected from the 16-byte fixed header alone, without waiting for the body.
        let over = v2(0x21, 0x11, &vec![0; MAX_V2 - 15]);
        assert_eq!(parse(&over[..16]), Invalid);
        assert_eq!(parse(&over), Invalid);
    }

    #[test]
    fn v2_malformed() {
        for (ver_cmd, fam, body) in [
            (0x11, 0x11, inet_body()),  // version 1
            (0x31, 0x11, inet_body()),  // version 3
            (0x22, 0x11, inet_body()),  // command 2
            (0x21, 0x11, vec![0; 11]),  // INET too short
            (0x21, 0x21, vec![0; 35]),  // INET6 too short
            (0x21, 0x41, inet_body()),  // unknown family
            (0x21, 0x13, inet_body()),  // unknown transport
            (0x21, 0x10, inet_body()),  // UNSPEC transport with INET
            (0x21, 0x01, inet_body()),  // UNSPEC family with STREAM
            (0x21, 0x02, inet_body()),  // UNSPEC family with DGRAM
            (0x21, 0x12, inet_body()),  // UDP4
            (0x21, 0x22, inet6_body()), // UDP6
            (0x21, 0x32, vec![0; 216]), // UNIX DGRAM
        ] {
            assert_eq!(
                parse(&v2(ver_cmd, fam, &body)),
                Invalid,
                "{ver_cmd:#x} {fam:#x}"
            );
        }
    }
}
