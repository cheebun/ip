# Tasks: ip V1

Plan: [tasks/plan.md](plan.md). Spec: [SPEC.md](../SPEC.md).
All image builds and smoke tests run on GitHub Actions; locally only `cargo fmt/clippy/test`.

## Phase 1: Skeleton, repo, cross-build on Actions (fail fast)

- [x] **Task 1: Walking skeleton + CI (Rust checks)** — done 2026-12-04, commit 33643c1
  - Description: Verify `rustc`, `cargo`, `gh auth status`; re-check axum/tokio latest. `git init`; Cargo project; `router()` in `lib.rs` serving `/`, `HEAD /`, `/healthz`, 404, 405 with client IP = TCP peer (canonicalised) for now; `main.rs` with `LISTEN_ADDR`, startup line, graceful shutdown. `ci.yml` job `rust`: fmt, clippy, test (actions pinned by verified SHA).
  - Acceptance: `curl localhost:8080` → `127.0.0.1`; `curl -6 'http://[::1]:8080'` → `::1`; router tests pass.
  - Verify: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
  - Files: `Cargo.toml`, `.gitignore`, `src/main.rs`, `src/lib.rs`, `tests/http.rs`, `.github/workflows/ci.yml`
  - Size: M · Depends on: none

- [x] **Task 2: Rebuild history, create repo, first push** — done 2026-12-04, root 8787ca1 (GitHub, verified), 4b2f4d8, branch `master`, CI green *(owner confirms the exact commands)*
  - Description: Replace unpushed commit 33643c1 with `Initial commit` (.gitignore, MIT LICENSE, 3-line README) + `feat: init ip service` (everything else, Cargo `license = "MIT"`); then `gh repo create cheebun/ip --public --source . --remote origin --push`.
  - Acceptance: `rust` CI job green on `master`.
  - Verify: `gh run watch`
  - Size: XS · Depends on: 1

- [x] **Task 3: Multi-platform Dockerfile + smoke on Actions** — done 2026-12-04, ee503e0, all 6 platforms green first try
  - Description: `FROM --platform=$BUILDPLATFORM rust:1.100-slim-trixie` cross-builds `$TARGETPLATFORM` (target/linker table in SPEC); runtime `gcr.io/distroless/cc-debian13:nonroot`; confirm distroless `arm` = `linux/arm/v7`. `scripts/smoke.sh <image> <platform>`. `ci.yml` job `image`: matrix of 6 platforms, QEMU + buildx, `--load`, smoke, GHA cache.
  - Acceptance: all 6 matrix jobs green; image runs as uid 65532.
  - Verify: push → `gh run watch`
  - Files: `Dockerfile`, `.dockerignore`, `scripts/smoke.sh`, `.github/workflows/ci.yml`
  - Size: M · Depends on: 2

### Checkpoint A
- [x] Skeleton builds and passes smoke on all 6 platforms on Actions; owner informed of any platform caveat

## Phase 2: Client IP resolution (pushes keep CI running all 6 platforms)

- [x] **Task 4: Trust list** — done 2026-12-04 (394e6fb + 739a15e on task4-trust)
  - Description: CIDR/IP parsing and matching (hand-written), keywords `private` and `cloudflare`, `TRUSTED_PROXIES` parsing (unset → `private,cloudflare`; empty → none; invalid → startup error). Cloudflare ranges from `https://www.cloudflare.com/ips-v4` and `/ips-v6`, URL + date recorded.
  - Acceptance: unit tests for `/0`, `/32`, `/128`, keywords, invalid input, no v4/v6 cross-match.
  - Verify: `cargo test trust`
  - Files: `src/trust.rs`, `src/cloudflare.rs`, `src/lib.rs`
  - Size: S · Depends on: 1

- [x] **Task 5: `client_ip` resolution and wiring** — done 2026-12-04
  - Description: Right-to-left walk exactly as SPEC "Client IP resolution"; router uses it via `ConnectInfo`; `None` → 500.
  - Acceptance: every unit case in SPEC Testing Strategy passes; router 500 path tested.
  - Verify: `cargo test`
  - Files: `src/client_ip.rs`, `src/lib.rs`, `src/main.rs`, `tests/http.rs`
  - Size: M · Depends on: 4

- [x] **Task 6: PROXY protocol parsers** — done 2026-12-04 (8f4346c on task6-proxy)
  - Description: Pure parsers for v1 (≤107 bytes) and v2 (≤4096 bytes; PROXY/LOCAL; INET/INET6/UNSPEC; skip TLVs) returning consumed length + optional source address.
  - Acceptance: unit tests for valid, truncated, oversize, malformed inputs.
  - Verify: `cargo test proxy_protocol`
  - Files: `src/proxy_protocol.rs`
  - Size: S · Depends on: 1

- [x] **Task 7: Channel-fed listener**
  - Description: Check axum 0.8 `serve::Listener`/`Connected` signatures on docs.rs first. Accept loop → per-connection task: if peer trusted, peek (5 s timeout) for PROXY signature, consume header, set `proxied`; send `(stream, Conn)` over mpsc; `Listener::accept` receives. Wire into `main.rs`. Extend `smoke.sh` with a PROXY v1 case.
  - Acceptance: real-socket tests from SPEC (v1/v2 trusted, untrusted rejected, plain HTTP from trusted, silent client doesn't block, timeout closes).
  - Verify: `cargo test --test listener`; `printf 'PROXY TCP4 1.2.3.4 5.6.7.8 1 2\r\nGET / HTTP/1.0\r\n\r\n' | nc localhost 8080` → `1.2.3.4`
  - Files: `src/proxy_protocol.rs`, `src/main.rs`, `src/lib.rs`, `tests/listener.rs`, `scripts/smoke.sh`
  - Size: M · Depends on: 5, 6

### Checkpoint B
- [x] CI green (Rust + 6-platform image) on `master`
- [x] Review with owner before release work (independent review; 2 medium DoS findings fixed)

## Phase 3: Release and docs

- [x] **Task 8: Release workflow (release-plz)** — done 2026-12-04 (b7dc68d)
  - Description: Verify current release-plz action version/inputs/outputs and how it handles an unpublished crate (`publish = false`, git-tag based). `release.yml` per SPEC: release-pr job, release job, then (only if released) build 6 platforms, push `:sha-<short>` → smoke each platform by digest → `imagetools create :X.Y.Z`. Enable repo setting "Allow GitHub Actions to create and approve pull requests" (owner confirms the `gh api` call).
  - Acceptance: workflow lints clean; reuses `smoke.sh`; pushing to `master` opens a release PR for `0.1.0`.
  - Verify: `actionlint` if available; release PR appears on GitHub
  - Files: `.github/workflows/release.yml`, `release-plz.toml`
  - Size: S · Depends on: 3

- [x] **Task 9: README** — done 2026-12-04 (a9557d9, 160a071, 2fae013)
  - Description: Expand the 3-line README: usage, `LISTEN_ADDR`, `TRUSTED_PROXIES`, one snippet each for Cloudflare, Envoy, nginx, Caddy, HAProxy (HTTP + PROXY), Traefik, Pingora; Docker caveats; cluster and Cloudflare notes. (MIT `LICENSE` already lands in the Initial commit.)
  - Acceptance: SPEC Success Criterion 4 fully covered; snippets match implemented behaviour.
  - Verify: manual review
  - Files: `README.md`
  - Size: S · Depends on: 7

## Phase 4: Publish *(owner confirms the exact commands)*

- [x] **Task 10: Release v0.1.0** — done 2026-12-04, `ghcr.io/cheebun/ip@sha256:08f5b1ac324b1785ba197975a3ee7e88330114d9550053e3a3ec93fbebdac462`
  - Description: Owner merges the release-plz PR; release-plz tags `v0.1.0`; image jobs run; owner flips package to public if needed.
  - Acceptance: `ghcr.io/cheebun/ip:0.1.0` manifest list with 6 platforms; anonymous pull works for each; digest handed to owner.
  - Verify: `docker buildx imagetools inspect ghcr.io/cheebun/ip:0.1.0` (logged out)
  - Size: XS · Depends on: 8, 9, B

### Checkpoint: Complete
- [x] All SPEC Success Criteria met

---

# Tasks: v0.2 Helm chart

Spec: [SPEC-helm-chart.md](../SPEC-helm-chart.md). Plan: [plan.md](plan.md) "v0.2". H1–H3 run in parallel worktrees; nothing is pushed before H4.

- [x] **H1: Chart + CI chart job** — done 2026-12-06
  - Description: `charts/ip/` (Chart.yaml with `# x-release-please-version` on `version`/`appVersion` = 0.1.0, values.yaml, templates for Deployment, Service, HTTPRoute, Ingress, PDB, helpers, NOTES.txt, .helmignore). `ci.yml`: `branches-ignore: [gh-pages]`; job `chart`: helm lint, `helm template` per toggle with field asserts, kind install of the CI image, `/healthz` + `/` via port-forward. Actions pinned by SHA.
  - Acceptance: lint + all template variants pass locally (if helm is installable) and in CI; kind install green.
  - Files: `charts/ip/**`, `.github/workflows/ci.yml`
  - Size: M · Depends on: none

- [x] **H2: Release pipeline (release-please + chart publish)** — done 2026-12-06
  - Description: `release-please-config.json`, `.release-please-manifest.json` (`{".": "0.1.0"}`), delete `release-plz.toml`, drop `## [Unreleased]` from CHANGELOG.md, `release.yml`: release-please job → test → image → publish (index digest as output) → chart (digest into values, version check, `helm push` OCI, `gh release upload`, `helm repo index --merge` on gh-pages).
  - Acceptance: actionlint clean; no `latest`; no release-plz left.
  - Files: `release-please-config.json`, `.release-please-manifest.json`, `release-plz.toml`, `CHANGELOG.md`, `.github/workflows/release.yml`
  - Size: M · Depends on: none (chart path agreed with H1)

- [x] **H3: README "Install with Helm"** — done 2026-12-06
  - Description: both install commands, key values, Cilium Gateway HTTPRoute example, `trustedProxies` note; development section mentions release-please instead of release-plz.
  - Files: `README.md`
  - Size: S · Depends on: none

- [x] **H4: Close PR #2, merge H1–H3, push** — done 2026-12-06 (5b5276f, release PR #3)
  - Acceptance: CI green incl. `chart`; release-please opens a 0.2.0 PR bumping Cargo.toml, Cargo.lock, CHANGELOG.md, Chart.yaml (both fields); no tag created.
  - Depends on: H1, H2, H3

- [x] **H5: gh-pages branch + enable Pages** — done 2026-12-06 (gh-pages dd9b18a)
  - Acceptance: `https://cheebun.github.io/ip/index.yaml` serves an empty index; no CI run on `gh-pages`.
  - Depends on: H4

- [x] **H6: Release v0.2.0** — done 2026-12-06 (d02c9c2; image `sha256:1e3050424c1d0b609ab790465cf4c5b200b46a9105edabf55af4e770aced5880`, chart OCI `sha256:4c1c452723dd6e441004d5993b2b22709cc1f59e0026e7c8b79025f73bf1e5b6`)
  - Acceptance: SPEC-helm-chart Success Criteria 3–4: image + chart from both sources, anonymous `helm pull` works, rendered image pinned to the 0.2.0 digest.
  - Depends on: H5
