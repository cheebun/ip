# Spec: ip — V1

Status: approved 2026-12-04 (open questions accepted as proposed). Supersedes the earlier owner-only draft (rightmost-XFF only, musl, `scratch`, amd64 only), which was never implemented.
Intent: [docs/intent/ip-service.md](docs/intent/ip-service.md).
Repository: `github.com/cheebun/ip` (this directory). The Kubernetes deployment of `ip.qibua.com` (stage 9) lives in the cluster repo and is out of scope here.

## Objective

An open-source, self-hostable HTTP service that returns the caller's public IP address as plain text, and gets it right behind any reverse proxy or CDN with at most one config line.

```
$ curl -4 ip.example.com   → 203.0.113.7
$ curl -6 ip.example.com   → 2001:db8::7
$ curl ip.example.com      → whichever family the client connected with
```

The service never chooses the address family; it reports what it was given. `-4`/`-6` behaviour comes from DNS (A + AAAA) and the client.

Users: the owner (`ip.qibua.com`, from terminals and scripts) and other self-hosters running the image or binary.

Topologies that must work with the same binary:

| Topology | What the service sees |
|---|---|
| Direct (bare binary, `docker run --network host`) | TCP peer = client |
| Behind Cloudflare | peer = Cloudflare edge; XFF ends with client |
| Behind Envoy / nginx / Caddy / HAProxy / Traefik / Pingora (HTTP mode) | peer = proxy; XFF (or nginx `X-Real-IP`) carries the client |
| Behind HAProxy / nginx in TCP mode | PROXY protocol v1/v2 header carries the client |
| Combinations (e.g. Cloudflare → HAProxy → Envoy → pod) | several trusted hops in the chain |

## Behaviour

| Request | Response |
|---|---|
| `GET /` or `HEAD /` | `200`, body `<ip>\n`, `Content-Type: text/plain; charset=utf-8`, `Cache-Control: no-store` |
| `GET /healthz` | `200`, body `ok\n` |
| Any other path | `404` |
| Any other method on `/` or `/healthz` | `405` |
| Client IP cannot be determined | `500`, body `unable to determine client ip\n` (raw header text is never echoed) |

No redirect from HTTP to HTTPS (plain `curl host` defaults to HTTP).

### Client IP resolution (security-critical)

Each request has a connection context: the TCP `peer`, plus `proxied` = the source address from a PROXY protocol header if one was accepted (see below).

```
hops, right to left:
  1. peer
  2. proxied (if any)
  3. X-Forwarded-For entries, right to left
     (multiple XFF headers = concatenated in order, comma-separated)
     if there is no XFF header at all: X-Real-IP (single value) instead
walk:
  for each hop:
    parse; if it does not parse → 500
    ip = ip.to_canonical()            # ::ffff:a.b.c.d → a.b.c.d (dual-stack socket peers)
    if ip ∉ trusted → return ip       # first untrusted hop is the client
    last = ip
chain exhausted (every hop trusted):
  if last ∈ Cloudflare ranges and CF-Connecting-IP parses → return it
  return last
```

- "Cloudflare ranges" in the last step are the compiled-in ranges, checked regardless of `TRUSTED_PROXIES` (the hop already had to be trusted to get there).

- Entries are trimmed; `ip:port` and `[ipv6]:port` forms are accepted (the port is dropped). Anything else, including `unknown`, does not parse.
- Entries left of the client are never parsed or used. A spoofed `X-Forwarded-For: 1.2.3.4` from an untrusted client is ignored because the walk stops at that client.
- A trusted hop is only returned when the whole chain is trusted (e.g. a LAN client connecting directly).
- Output is `IpAddr` `Display` (IPv6 compressed, lowercase).

### Trusted proxies

`TRUSTED_PROXIES` is a comma-separated list of CIDRs, bare IPs, and two keywords:

- `cloudflare` → Cloudflare's published ranges, compiled in (source and fetch date recorded in the source file).
- `private` → `127.0.0.0/8`, `::1/128`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10`, `169.254.0.0/16`, `fe80::/10`, `fc00::/7`.

Unset → `private,cloudflare`. Empty string → trust nothing (peer is always the answer). Invalid entry → refuse to start with a clear error.

### PROXY protocol

- Accepted only from a trusted peer. Detection by peeking the first bytes: v1 `PROXY ` or the 12-byte v2 signature. A connection from a trusted peer without the signature is served as plain HTTP. An untrusted peer sending a PROXY header gets it parsed as HTTP, i.e. `400`.
- v1: header ≤ 107 bytes including CRLF. v2: total header ≤ 4096 bytes, else close. `LOCAL` command and `UNKNOWN`/`AF_UNSPEC` families → no `proxied` address (peer is used).
- v2 family/transport byte: with command `PROXY` only `0x00` (UNSPEC), `0x11` (TCP over IPv4), `0x21` (TCP over IPv6) and `0x31` (UNIX stream) are accepted; UNSPEC and UNIX give no `proxied` address; anything else (including DGRAM) → close. With command `LOCAL` the family byte is ignored (as the spec requires).
- The first bytes of every connection from a trusted peer must arrive within 5 s, plain HTTP included (detection waits for them), else close.
- Detection and parsing run in a per-connection task, so a slow or silent client never blocks accepting other connections. Ready connections are handed to `axum::serve` through a custom `axum::serve::Listener` fed by a channel.

## Runtime

- `LISTEN_ADDR`, default `[::]:8080` (one dual-stack socket).
- Every connection, trusted or not, is closed after 30 s without receiving data (idle-read timeout; covers half-sent requests and idle keep-alive).
- Graceful shutdown on SIGTERM/SIGINT, capped at 10 s; then the process exits 0 after printing `shutdown: drain timed out` to stderr.
- No request logging (client IPs are personal data). One startup line: listen address and the resolved trust list summary.

## Tech Stack

Verified 2026-12-03/04 (re-check when implementation starts):

| Item | Version / tag | Source |
|---|---|---|
| Rust (stable) | 1.100.1 (2026-11-27) | [blog.rust-lang.org](https://blog.rust-lang.org/2026/11/27/Rust-1.100.1/) |
| axum | 0.8.9 (2026-04-14) | [docs.rs/crate/axum](https://docs.rs/crate/axum/latest) |
| tokio | 1.54.1 (2026-10-21); features `rt-multi-thread`, `macros`, `net`, `signal`, `time`, `sync`, `io-util` | [docs.rs/crate/tokio](https://docs.rs/crate/tokio/latest/source/README.md) |
| Builder image | `rust:1.100-slim-trixie` (has amd64, arm64, arm/v7, riscv64, ppc64le, s390x) | Docker Hub `library/rust` tags, checked 2026-12-04 |
| Runtime image | `gcr.io/distroless/cc-debian13:nonroot` (amd64, arm64, arm, s390x, ppc64le, riscv64) | [distroless README](https://github.com/GoogleContainerTools/distroless), checked 2026-12-04 |

Runtime dependencies: axum and tokio only. CIDR matching and PROXY protocol parsing are hand-written. Dev-dependencies may add `tower` (for `oneshot`) and `http-body-util`. GitHub Actions are pinned by commit SHA; their versions are verified when the workflows are written.

## Build and Platforms

- glibc build, linked against Debian 13 (trixie) glibc in both builder and runtime, so no `GLIBC_x.y not found` at startup.
- Multi-stage Dockerfile: builder stage `FROM --platform=$BUILDPLATFORM` cross-compiles for `$TARGETPLATFORM` with Debian's cross GCC as linker; runtime stage copies the binary into distroless/cc and runs as `nonroot` (65532).

| Docker platform | Rust target | Cross linker package |
|---|---|---|
| linux/amd64 | `x86_64-unknown-linux-gnu` | native |
| linux/arm64 | `aarch64-unknown-linux-gnu` | `gcc-aarch64-linux-gnu` |
| linux/arm/v7 | `armv7-unknown-linux-gnueabihf` | `gcc-arm-linux-gnueabihf` |
| linux/riscv64 | `riscv64gc-unknown-linux-gnu` | `gcc-riscv64-linux-gnu` |
| linux/ppc64le | `powerpc64le-unknown-linux-gnu` | `gcc-powerpc64le-linux-gnu` |
| linux/s390x | `s390x-unknown-linux-gnu` | `gcc-s390x-linux-gnu` |

## Commands

```bash
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

All image builds and smoke tests run on GitHub Actions; local Docker is optional. The CI equivalent per platform:

```bash
docker buildx build --platform <p> -t ip:ci --load .
scripts/smoke.sh ip:ci <p>   # run the image under QEMU, check /healthz and /
```

## Project Structure

```
Cargo.toml / Cargo.lock
src/main.rs            → env config, startup line, serve, graceful shutdown
src/lib.rs             → router(trust) -> Router; re-exports for tests
src/trust.rs           → CIDR parsing/matching, keywords, TRUSTED_PROXIES parsing
src/cloudflare.rs      → compiled-in Cloudflare ranges (source URL + fetch date in a comment)
src/client_ip.rs       → pure fn: (conn, headers, trust) -> Option<IpAddr>
src/proxy_protocol.rs  → pure v1/v2 parsers + the channel-fed Listener
tests/http.rs          → router tests (oneshot + MockConnectInfo)
tests/listener.rs      → real-socket tests for PROXY protocol and slow clients
scripts/smoke.sh       → per-platform container smoke test (CI and local)
Dockerfile, .dockerignore
.github/workflows/ci.yml       → fmt, clippy, test; 6-platform matrix build + smoke on every push/PR
.github/workflows/release.yml  → on tag v*: test, build 6 platforms, smoke, publish
README.md              → usage, config, per-proxy snippets, Docker caveats
LICENSE                → MIT, "Copyright (c) 2026 cheerlon"
docs/intent/ip-service.md
```

## Code Style

Resolution stays a pure function so every topology is a table-driven unit test:

```rust
pub struct Conn {
    pub peer: IpAddr,
    pub proxied: Option<IpAddr>,
}

pub fn client_ip(conn: &Conn, headers: &HeaderMap, trust: &Trust) -> Option<IpAddr> {
    // walk as specified in "Client IP resolution"; None → 500
}
```

Small functions, no `unwrap()` outside tests and startup config, errors as `Option`/`Result`. Comments only for the why.

## Testing Strategy

- **Unit, `client_ip`** (table-driven): direct client; direct client with spoofed XFF / X-Real-IP / CF-Connecting-IP (all ignored); behind one private proxy; Cloudflare → origin; Cloudflare → HAProxy → Envoy chain; nginx overwriting XFF with the CF address only + `CF-Connecting-IP`; X-Real-IP when no XFF; multiple XFF headers; whitespace; `ip:port` and `[v6]:port`; `unknown`/garbage at the client position → `None`; garbage left of the client → ignored; all-trusted chain → leftmost; IPv4-mapped peer → IPv4; trust list empty → peer.
- **Unit, `trust`**: CIDR edge prefixes (`/0`, `/32`, `/128`), keywords, invalid entries rejected, IPv4 vs IPv6 never cross-match.
- **Unit, `proxy_protocol`**: v1 TCP4/TCP6/UNKNOWN; v2 PROXY/LOCAL, IPv4/IPv6/UNSPEC, with TLVs; truncated, oversize and malformed headers rejected.
- **Router (`tests/http.rs`)**: `/` 200 + body + headers; `HEAD /` empty body; `/healthz`; 404; 405; 500 path.
- **Listener (`tests/listener.rs`)**, real sockets on loopback: PROXY v1 and v2 from a trusted peer set the client; PROXY header from an untrusted peer (trust list empty) is rejected; plain HTTP from a trusted peer works; a silent connection does not block a second connection; header timeout closes the silent one.
- **Smoke (release, per platform under QEMU)**: container starts as non-root, `/healthz` ok, `/` returns the expected address.

## CI / Release

- `ci.yml`: fmt, clippy, test; then a matrix job per platform: `buildx build --load` + `scripts/smoke.sh` (GHA build cache). No push.
- Versioning: **release-plz** (chosen 2026-12-04). Commits follow Conventional Commits. `release-plz.toml` sets `publish = false` (no crates.io; versions come from git tags). Tag format `vX.Y.Z`; first release `v0.1.0`.
- `release.yml` on push to `master`, one workflow so no PAT is needed (tags created with `GITHUB_TOKEN` do not trigger other workflows):
  1. `release-pr` job: release-plz opens/updates the release PR (version bump in `Cargo.toml`/`Cargo.lock` + `CHANGELOG.md`).
  2. `release` job: release-plz creates the tag and GitHub Release when a release PR was merged; exposes whether a release happened and its version.
  3. Only if released: fmt/clippy/test on the tag → build each of the 6 platforms and push it untagged by digest → `scripts/smoke.sh` per platform against that digest → `docker buildx imagetools create` makes one manifest list tagged `:X.Y.Z` and `:sha-<short>`. No tag exists until every platform passed.
  No `latest`. Uses `GITHUB_TOKEN` with `contents: write`, `pull-requests: write`, `packages: write`; no other secrets. Repo setting "Allow GitHub Actions to create and approve pull requests" must be on. OCI labels include `org.opencontainers.image.source` and `licenses`.
- The owner's release gate is merging the release PR.
- Package visibility: public.

## Boundaries

- **Always:** keep `client_ip` pure with a test per topology; canonicalise before trust checks; accept PROXY headers only from trusted peers; show push/tag commands to the owner before running them; verify versions before writing them.
- **Ask first:** new endpoints; new runtime dependencies; changing the default trust list; adding a platform; changing package visibility.
- **Never:** return a trusted hop while an untrusted one exists in the chain; parse entries left of the client; log client IPs; echo raw header text; push a `latest` tag.

## Success Criteria

1. `cargo fmt --check`, `clippy -D warnings`, `cargo test` pass locally and in CI; every topology row and test case above is covered.
2. Public repo `cheebun/ip` exists, history starts with `Initial commit` (`.gitignore`, MIT `LICENSE`, short `README.md`) followed by `feat: init ip service`, matching the owner's other repos; CI green on `master`.
3. Tag `v0.1.0` produces `ghcr.io/cheebun/ip:0.1.0`, a manifest list with all 6 platforms, each of which passed the smoke test; anonymous `docker pull --platform <p>` works for every platform.
4. README documents `TRUSTED_PROXIES`, `LISTEN_ADDR`, one config snippet each for Cloudflare, Envoy, nginx, Caddy, HAProxy (HTTP and PROXY mode), Traefik and Pingora, plus the Docker caveat below.
5. The manifest-list digest is handed to the owner for stage 9.

## Operator Notes (go into README)

- Docker port publishing may hide the client address (docker-proxy, IPv6 without ip6tables, Docker Desktop on macOS): the service then sees a bridge/VM gateway address and no software can recover the client. Use `--network host` or the bare binary for direct exposure.
- Cluster: if pod/node addresses are not in `private` (e.g. public IPv6 pod CIDRs), add them to `TRUSTED_PROXIES`, otherwise the proxy address is returned.
- Cloudflare: disable "Always Use HTTPS" for the hostname (plain `curl` would get a redirect) and keep "Pseudo IPv4" off.

## Out of Scope (Deferred)

- `Forwarded` (RFC 7239) and `True-Client-IP` headers — no proxy in the target list needs them.
- Runtime refresh of Cloudflare ranges — would need an HTTP client dependency; ranges change rarely.
- JSON/other formats, geo/ASN lookup, reverse DNS, rate limiting, `ipv4.`/`ipv6.` hostnames.
- Testing on real non-amd64/arm64 hardware (QEMU smoke only).
- `ip.qibua.com` stage 9 manifests and cluster e2e verify (cluster repo).

## Resolved Questions (2026-12-04)

1. If the GHCR package starts private, the owner flips it to public once in the web UI.
2. Default `private` keeps `100.64.0.0/10` (CGNAT / Tailscale).
