# Implementation Plan: ip V1

Source spec: [SPEC.md](../SPEC.md) (approved 2026-12-04). Intent: [docs/intent/ip-service.md](../docs/intent/ip-service.md).
Tasks: [tasks/todo.md](todo.md).

## Overview

Build the self-hostable IP echo service (axum + tokio), its trust-chain client-IP resolution, PROXY protocol support, a 6-platform distroless image, CI/release workflows and README; then publish `v0.1.0` to GHCR after the owner confirms push/tag commands.

## Architecture Decisions

- **All image builds on GitHub Actions.** Locally only `cargo fmt/clippy/test`. So the public repo is created right after the skeleton (Task 2), and every push runs the 6-platform matrix build + smoke.
- **Walking skeleton first, cross-build second.** The riskiest non-code part is cross-compiling 6 glibc targets and running them under QEMU; it is proven on a trivial binary (Task 3) before any real logic exists.
- **Pure core, thin shell.** `trust`, `client_ip` and the PROXY parsers are pure and table-tested; sockets only appear in the listener (Task 6).
- **Channel-fed `axum::serve::Listener`.** A background accept loop spawns one task per connection for PROXY detection (5 s timeout), then sends ready connections over an mpsc channel; `accept()` reads from it. Keeps `axum::serve` (graceful shutdown) and avoids a slow client blocking accept. No new runtime dependency.
- **Release promotes a tested digest.** Push `:sha-<short>`, smoke-test each platform by digest, then `imagetools create` the version tag — the version tag never points at an untested image.
- **Execution:** per the owner's rules, implementation runs in subagents (sonnet), verification in haiku; one file owner per agent; push/tag commands are shown to the owner before running.

## Dependency Graph

```
1 skeleton + CI ── 2 repo + push ── 3 Dockerfile + 6-platform CI ── 8 release.yml ──┐
1 ──┬── 4 trust ──── 5 client_ip ──┐                                                 ├── 10 tag + publish
    └── 6 PROXY parsers ───────────┴── 7 listener ── 9 README + licenses ────────────┘
```

Parallel-safe: 3 ∥ 4 ∥ 6 (disjoint files).

## Risks and Mitigations

| Risk | Impact | Mitigation |
|---|---|---|
| A cross target fails to link (riscv64/s390x/arm) | High | Task 3 proves all 6 on the skeleton before real code |
| Repo is public from the skeleton onward | Low | Only code meant to be open; no secrets in the repo; README lands in Task 9 |
| 6-platform CI on every push is slow | Low | GHA cache; matrix jobs run in parallel; free for public repos |
| QEMU smoke too slow / flaky for s390x or riscv64 | Med | Smoke only starts the binary and does 2 requests; generous timeout; one retry |
| axum 0.8 `Listener` / `Connected` API differs from assumption | Med | Task 6 starts by checking docs.rs for the exact trait signatures |
| Test topology can't produce an untrusted peer on loopback | Low | Trust list is injectable; tests use an empty list |
| GHCR package starts private | Low | Owner flips it once in the web UI (resolved Q1) |
| Cloudflare ranges go stale | Low | Source URL + fetch date in `src/cloudflare.rs`; `TRUSTED_PROXIES` override |
| `docker-proxy` hides client IP | Low | Documented in README; not fixable in software |

## Open Questions

None. (Spec questions resolved 2026-12-04.)

---

# Implementation Plan: v0.2 Helm chart (delta)

Source spec: [SPEC-helm-chart.md](../SPEC-helm-chart.md) (approved 2026-12-06). Tasks: [todo.md](todo.md) "v0.2".

## Decisions

- **Chart, pipeline and README are built in parallel worktrees, pushed together.** The chart is a `feat` commit; pushing it while release-plz is still active would only grow PR #2. release-please needs `charts/ip/Chart.yaml` to exist for its extra-file. So H1–H3 merge locally and land in one push, right after PR #2 is closed.
- **One agent owns `release.yml`** (release-please switch + chart publish), avoiding two writers on one file.
- **`ci.yml` gets `branches-ignore: [gh-pages]`** in H1, so the `gh-pages` branch never runs Rust/image CI; `gh-pages` is created only after that lands.

## Dependency Graph

```
H1 chart + ci.yml ──┐
H2 release pipeline ├── H4 close PR #2 → merge + push ── H5 gh-pages + Pages ── H6 release v0.2.0
H3 README Helm ─────┘
```

## Risks

| Risk | Impact | Mitigation |
|---|---|---|
| release-please mis-reads existing tag/CHANGELOG | Med | Remove `## [Unreleased]`; check the opened PR bumps exactly 5 files to 0.2.0 before merging |
| Chart publish only testable on a real release | Med | CI runs lint/template/kind install; publish steps reviewed with actionlint; v0.2.0 run watched |
| `ghcr.io/cheebun/charts/ip` created private | Low | Owner flips once |
| kind on GitHub runners flaky | Low | One retry; timeouts on rollout |
