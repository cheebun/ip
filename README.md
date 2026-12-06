# ip

Self-hostable HTTP service that returns the caller's public IP address as plain text, and gets it right behind reverse proxies and CDNs.

```console
$ curl -4 ip.example.com
203.0.113.7
$ curl -6 ip.example.com
2001:db8::7
```

The service never picks the address family: `-4`/`-6` work when the hostname has both A and AAAA records, and a plain `curl ip.example.com` shows whichever family the client connected with.

## Run

Docker (published on the first release; platforms `linux/amd64`, `linux/arm64`, `linux/arm/v7`, `linux/riscv64`, `linux/ppc64le`, `linux/s390x`; tags are `X.Y.Z`, there is no `latest`):

```sh
docker run -p 8080:8080 ghcr.io/cheebun/ip:<version>
```

When clients connect to the container directly (no proxy in front), use host networking so the service sees their real address (see [Caveats](#caveats)):

```sh
docker run --network host ghcr.io/cheebun/ip:<version>
```

Bare binary:

```sh
cargo build --release
./target/release/ip
```

On startup it prints one line, e.g. `listening on [::]:8080, trusting 21 v4 + 10 v6 networks`.

## Install with Helm

The chart `ip` is released together with the image and shares its version. Install it from the OCI registry:

```sh
helm install ip oci://ghcr.io/cheebun/charts/ip --version <version>
```

or from the classic Helm repository:

```sh
helm repo add cheebun https://cheebun.github.io/ip
helm install ip cheebun/ip --version <version>
```

Key values:

| Value | Default | Meaning |
|---|---|---|
| `replicaCount` | `2` | Number of pods. |
| `image.repository` / `image.tag` / `image.digest` | `ghcr.io/cheebun/ip` / `appVersion` / pinned at release | The digest is written at release, so `helm install` runs the image that was tested with the chart. |
| `trustedProxies` | unset | Sets `TRUSTED_PROXIES`. Unset: the binary default `private,cloudflare`. `""`: trust nothing. |
| `service.type` | `ClusterIP` | `LoadBalancer` and `NodePort` get `externalTrafficPolicy: Local` to keep the client address. |
| `httpRoute.enabled` / `parentRefs` / `hostnames` | off | Gateway API `HTTPRoute` (`gateway.networking.k8s.io/v1`, Standard fields only; needs Gateway API v1.0 or newer). |
| `ingress.enabled` / `className` / `hosts` / `tls` | off | `networking.k8s.io/v1` Ingress. |
| `podDisruptionBudget.enabled` | off | PodDisruptionBudget with `minAvailable: 1`. |
| `resources`, `nodeSelector`, `tolerations`, `affinity` | | Usual pod scheduling and sizing. |

Example values for a Cilium Gateway (`helm install ip oci://ghcr.io/cheebun/charts/ip --version <version> -f values.yaml`):

```yaml
httpRoute:
  enabled: true
  parentRefs:
    - name: edge-gw
      namespace: edge
  hostnames:
    - ip.example.com
trustedProxies: "private,cloudflare,2001:db8:100::/56"   # add your node/pod CIDRs if they are public
```

The Gateway's Envoy reaches the pod from node or pod addresses; if those are public (e.g. public IPv6), add them to `trustedProxies`, otherwise the Envoy address is returned.

## Endpoints

| Request | Response |
|---|---|
| `GET /` | `200`, body `<ip>\n`, `Content-Type: text/plain; charset=utf-8`, `Cache-Control: no-store` |
| `HEAD /` | `200`, same headers, empty body |
| `GET /healthz` | `200`, body `ok\n` |
| Any other path | `404` |
| Any other method | `405` |
| Client IP cannot be determined (e.g. `X-Forwarded-For: unknown` from a trusted proxy) | `500`, body `unable to determine client ip\n` |

There is no HTTP-to-HTTPS redirect, so plain `curl host` works.

## Configuration

| Variable | Default | Meaning |
|---|---|---|
| `LISTEN_ADDR` | `[::]:8080` | Socket address to bind. `[::]` is one dual-stack socket; use `0.0.0.0:8080` for IPv4 only. |
| `TRUSTED_PROXIES` | `private,cloudflare` | Proxies whose forwarding information is believed. |

`TRUSTED_PROXIES` is a comma-separated list of CIDRs (`198.51.100.0/24`, `2001:db8::/32`), bare addresses (`198.51.100.10`) and two keywords (lowercase):

- `private`: `127.0.0.0/8`, `::1/128`, `10.0.0.0/8`, `172.16.0.0/12`, `192.168.0.0/16`, `100.64.0.0/10`, `169.254.0.0/16`, `fe80::/10`, `fc00::/7`.
- `cloudflare`: Cloudflare's 22 published ranges (15 IPv4, 7 IPv6), compiled in from <https://www.cloudflare.com/ips/> on 2026-12-04 (`src/cloudflare.rs`).

Rules:

- Unset: `private,cloudflare`.
- Set but empty (`TRUSTED_PROXIES=`): trust nothing; the answer is always the TCP peer.
- Any invalid entry: the service refuses to start, e.g. `invalid TRUSTED_PROXIES entry: "foo"`.
- IPv4-mapped IPv6 entries such as `::ffff:10.0.0.1` are rejected (`... (use the IPv4 form)`); write `10.0.0.1`. Mapped addresses seen on the wire are converted to IPv4 before matching.

Example: `TRUSTED_PROXIES=private,cloudflare,198.51.100.10,2001:db8:1::/48`

## How the client IP is chosen

The service builds a list of hops, nearest first:

1. the TCP peer;
2. the source address from a PROXY protocol header, if the peer is trusted and sent one;
3. the `X-Forwarded-For` entries, right to left (several headers are joined in order); if there is no `X-Forwarded-For` at all, `X-Real-IP` instead.

It walks that list and returns the **first hop that is not trusted**. Entries further left are never parsed. If every hop is trusted (for example a LAN client connecting directly), it returns the leftmost one, unless that hop is a Cloudflare address and `CF-Connecting-IP` is present, in which case that header wins. This covers a proxy that overwrites `X-Forwarded-For` with the Cloudflare edge address.

Entries may be `ip`, `ip:port`, `[ipv6]` or `[ipv6]:port`. Anything else at the position of the answer (e.g. `unknown`) gives `500`.

Why spoofing does not work: a client connecting directly is itself an untrusted peer, so the walk stops at step 1 and its `X-Forwarded-For`, `X-Real-IP`, `CF-Connecting-IP` and PROXY headers are ignored (a PROXY header from an untrusted peer is just a malformed HTTP request). Behind a proxy, whatever the client wrote sits to the left of the address the proxy appended, so it is never reached.

## Behind a proxy

The proxy must either append the client to `X-Forwarded-For` or send a PROXY protocol header (`X-Real-IP` is only safe if the proxy also strips any incoming `X-Forwarded-For`). Its own address (as seen by the service) must be in `TRUSTED_PROXIES`. Addresses covered by `private` or `cloudflare` need nothing; anything else, such as a proxy reaching the service over a public address, must be added.

A proxy that itself sits behind another proxy must be told to keep the incoming `X-Forwarded-For` (Caddy `trusted_proxies`, Traefik `forwardedHeaders.trustedIPs`); otherwise the service only sees the front proxy's address. Cloudflare in front is the exception, thanks to `CF-Connecting-IP`.

### Cloudflare

<!-- https://developers.cloudflare.com/fundamentals/reference/http-headers/ -->
No configuration: Cloudflare appends the client to `X-Forwarded-For` and sets `CF-Connecting-IP`, and its ranges are trusted by default.

- Turn off **Always Use HTTPS**, or plain `curl ip.example.com` gets a redirect. It is zone-wide; if other hostnames need the redirect, turn it off and use a Single Redirect rule that excludes this hostname. <!-- https://developers.cloudflare.com/ssl/edge-certificates/additional-options/always-use-https/ -->
- Keep **Pseudo IPv4** off; `Overwrite Headers` replaces IPv6 clients with fake IPv4 addresses. <!-- https://developers.cloudflare.com/network/pseudo-ipv4/ -->

### Envoy

<!-- https://www.envoyproxy.io/docs/envoy/latest/configuration/http/http_conn_man/headers#x-forwarded-for -->
On the edge listener's HTTP connection manager, so Envoy appends the downstream address to `X-Forwarded-For`:

```yaml
typed_config:
  "@type": type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager
  use_remote_address: true
```

Envoy's address must be in `TRUSTED_PROXIES` (it is if it is private).

### nginx

<!-- https://nginx.org/en/docs/http/ngx_http_proxy_module.html#var_proxy_add_x_forwarded_for -->
HTTP:

```nginx
location / {
    proxy_pass http://127.0.0.1:8080;
    proxy_set_header X-Forwarded-For $proxy_add_x_forwarded_for;
}
```

Do not set only `X-Real-IP $remote_addr`: the client's own `X-Forwarded-For` would pass through and win over `X-Real-IP`, so the caller could pick the answer.

<!-- https://nginx.org/en/docs/stream/ngx_stream_proxy_module.html#proxy_protocol -->
TCP (stream) mode with PROXY protocol (`proxy_protocol v2;` needs nginx 1.31.4+):

```nginx
stream {
    server {
        listen 80;
        proxy_pass 127.0.0.1:8080;
        proxy_protocol on;
    }
}
```

nginx's address must be in `TRUSTED_PROXIES` (loopback and private addresses are by default).

### Caddy

<!-- https://caddyserver.com/docs/caddyfile/directives/reverse_proxy#defaults -->
`reverse_proxy` sets or augments `X-Forwarded-For` by default:

```caddy
ip.example.com {
    reverse_proxy 127.0.0.1:8080
}
```

Caddy ignores incoming `X-Forwarded-For` from clients outside its `trusted_proxies`. Caddy's address must be in `TRUSTED_PROXIES`.

### HAProxy

<!-- https://docs.haproxy.org/3.2/configuration.html#4.2-option%20forwardfor -->
HTTP mode:

```haproxy
backend ip
    mode http
    option forwardfor
    server ip1 10.0.0.5:8080
```

<!-- https://docs.haproxy.org/3.2/configuration.html#5.2-send-proxy-v2 -->
TCP mode with PROXY protocol v2:

```haproxy
backend ip
    mode tcp
    server ip1 10.0.0.5:8080 send-proxy-v2
```

HAProxy's address must be in `TRUSTED_PROXIES`.

### Traefik

<!-- https://doc.traefik.io/traefik/reference/install-configuration/entrypoints/ -->
No configuration: Traefik appends the client to `X-Forwarded-For` by default. When Traefik itself is behind another proxy, trust that proxy in Traefik's static configuration, otherwise Traefik does not trust the incoming `X-Forwarded-For`:

```yaml
entryPoints:
  web:
    address: ":80"
    forwardedHeaders:
      trustedIPs:
        - "192.168.1.7"
```

Traefik's address must be in `TRUSTED_PROXIES`.

### Pingora

<!-- https://github.com/cloudflare/pingora/blob/0.9.1/docs/user_guide/modify_filter.md -->
<!-- https://github.com/cloudflare/pingora/blob/0.9.1/pingora-proxy/src/proxy_trait.rs -->
Pingora adds nothing by default; append the client in `upstream_request_filter` (pingora 0.9):

```rust
async fn upstream_request_filter(
    &self,
    session: &mut Session,
    upstream_request: &mut RequestHeader,
    _ctx: &mut Self::CTX,
) -> Result<()> {
    if let Some(addr) = session.client_addr().and_then(|a| a.as_inet()) {
        upstream_request.append_header("X-Forwarded-For", addr.ip().to_string())?;
    }
    Ok(())
}
```

Pingora's address must be in `TRUSTED_PROXIES`.

## Caveats

- **Docker port publishing can hide the client.** With `-p`, the service may see a bridge or VM gateway address instead of the client (docker-proxy, IPv6 without ip6tables, Docker Desktop on macOS). No software can recover the client from that. Worse, gateway addresses are usually private and therefore trusted by default, so a direct client could then set its own `X-Forwarded-For`. For direct exposure use `--network host` or the bare binary.
- **Default Cloudflare trust:** anyone who can send from Cloudflare addresses (Workers `fetch`/`connect()`, WARP egress) can set `X-Forwarded-For`, `CF-Connecting-IP` or a PROXY header and get any address back. Only that caller's own response is affected, but if the service is not behind Cloudflare, set `TRUSTED_PROXIES=private` (or your exact proxy CIDRs).
- **Kubernetes:** if pod or node addresses are not covered by `private` (e.g. public IPv6 pod CIDRs), add them to `TRUSTED_PROXIES`, otherwise the ingress or node address is returned. Exposing the pod without an ingress through a Service that SNATs (`externalTrafficPolicy: Cluster`) has the same problem as Docker port publishing; the [Helm chart](#install-with-helm) sets `externalTrafficPolicy: Local` when `service.type=LoadBalancer` (or `NodePort`).
- **Connection time limits:** a trusted peer must send its first bytes within 5 s of connecting (the service waits for a possible PROXY header), so proxies that pre-open upstream connections and leave them idle will see them closed. Any connection, trusted or not, is closed after 30 s without receiving data, including idle keep-alive connections. On SIGTERM/SIGINT, in-flight requests get at most 10 s to finish.
- **Testing with `nc` on macOS:** it half-closes the connection when stdin ends, and the response is lost. Keep it open:

  ```sh
  (printf 'PROXY TCP4 203.0.113.7 192.0.2.1 56324 8080\r\nGET / HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n'; sleep 1) | nc 127.0.0.1 8080
  ```

- **No request logging:** client addresses are personal data, so nothing is logged per request.

## Development

The toolchain is pinned in `rust-toolchain.toml`; rustup installs it automatically.

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs these, then builds the image for all six platforms and smoke-tests each one under QEMU with `scripts/smoke.sh`. It also lints the chart, renders it with each option turned on, and installs it in a kind cluster.

Releases use [release-please](https://github.com/googleapis/release-please): commits follow [Conventional Commits](https://www.conventionalcommits.org/), and one release PR bumps `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md` and the chart's `version`/`appVersion`. Merging it tags `vX.Y.Z` and publishes `ghcr.io/cheebun/ip:X.Y.Z` and the chart (OCI and GitHub Pages). Only `feat`, `fix` and breaking commits open a release PR.

## License

MIT, see [LICENSE](LICENSE).
