# Intent: ip — self-hostable "what is my IP" service

Confirmed: 2026-12-04 (via interview). Supersedes the "owner-only, rightmost-XFF-only" framing in the original SPEC.md.

- **Outcome:** An open-source, self-hostable service that returns the caller's public IP as plain text, correct behind any reverse proxy / CDN with at most one config line. `ip.qibua.com` is the owner's own instance.
- **Users:** The owner (terminals, scripts) and other self-hosters.
- **Client IP rule:** Build a chain = `X-Forwarded-For` entries + TCP peer (or PROXY-protocol source) as the rightmost hop. Walk right to left, skipping trusted proxies; the first untrusted address is the client. If no XFF and the peer is trusted, fall back to `X-Real-IP`, then `CF-Connecting-IP` (only when that hop is a Cloudflare address). If every hop is trusted, return the leftmost. A trusted peer address is never returned.
- **PROXY protocol:** v1 + v2, parsed only from trusted peers, with timeout and size cap, in a per-connection task (a slow client must not block accept).
- **Default trust list:** Cloudflare published ranges + private + loopback + ULA; overridable via `TRUSTED_PROXIES`.
- **Topologies to cover:** direct (binary or Docker), behind Cloudflare, behind Envoy / nginx / Caddy / HAProxy / Traefik / Pingora, and combinations (e.g. cluster behind Cloudflare).
- **Build:** glibc, cross-compiled in a multi-stage Dockerfile, runtime `gcr.io/distroless/cc-<debian>:nonroot` (builder on the same Debian release). Platforms: linux/amd64, arm64, arm/v7, riscv64, ppc64le, s390x. No Bazel.
- **Release:** Public repo `github.com/cheebun/ip`, license MIT (changed 2026-12-04 from MIT OR Apache-2.0 to match the owner's other repos). History starts with an `Initial commit` (.gitignore, LICENSE, short README) like the owner's other repos. Tag `v0.1.0` → QEMU smoke test of every platform image → push `ghcr.io/cheebun/ip:0.1.0` + `:sha-<short>` → hand over the manifest-list digest. Push and tag only after the owner confirms the exact commands.
- **Success:** Unit tests cover every topology above plus spoofed headers and an exhausted trust chain; CI and release green; anonymous pull works for all 6 platforms; README has a config snippet per proxy and documents Docker limits (docker-proxy / Docker Desktop lose the source IP; use `--network host` or the bare binary); SPEC.md rewritten for the open-source scope.
- **Constraints:** Runtime deps only axum + tokio (PROXY protocol parsed by hand; Cloudflare ranges compiled in); no client-IP logging; every version verified before it is written down.
- **Out of scope:** `Forwarded` (RFC 7239) and `True-Client-IP`; runtime refresh of Cloudflare ranges; Kubernetes stage 9 manifests and cluster e2e verify; testing on real non-amd64/arm64 hardware; JSON/geo/ASN/rate limiting/`ipv4.`/`ipv6.` hostnames.
- **Helm (added 2026-12-04, after v0.1.0):** chart in this repo, published in two formats (OCI `ghcr.io/cheebun/charts/ip` + classic repo on GitHub Pages), same version as the image, one release PR via release-please (replaces release-plz). See [SPEC-helm-chart.md](../../SPEC-helm-chart.md).
- **Operator notes (for docs):** In the cluster, pod CIDRs must be in `TRUSTED_PROXIES` if pod IPv6 is public. On Cloudflare, disable "Always Use HTTPS" (plain `curl` must not get a redirect) and "Pseudo IPv4".
