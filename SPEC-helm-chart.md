# Spec Delta: Helm chart, dual-format publishing, release-please

Status: implemented 2026-12-06 (v0.2.0)
Base spec: [SPEC.md](SPEC.md) (V1, shipped as `v0.1.0`). Intent: [docs/intent/ip-service.md](docs/intent/ip-service.md).

## Objective

Self-hosters (and the owner) install the service with Helm, from either an OCI registry or a classic Helm HTTP repository. The chart is versioned and released together with the image: one release PR, one tag, one version.

```bash
helm install ip oci://ghcr.io/cheebun/charts/ip --version 0.2.0
# or
helm repo add cheebun https://cheebun.github.io/ip && helm install ip cheebun/ip --version 0.2.0
```

## Current Behavior

- No chart; the cluster deployment was planned as hand-written manifests in the cluster repo (SPEC.md "Out of Scope").
- Versioning by release-plz (`release-plz.toml`, `.github/workflows/release.yml` jobs `release` / `release-pr`); PR #2 `chore: release v0.1.1` is open on a `release-plz-*` branch.

## New Behavior

### Chart (`charts/ip/`, `apiVersion: v2`)

| Resource | Default | Notes |
|---|---|---|
| Deployment | on | `replicaCount: 2`; image `ghcr.io/cheebun/ip`, pinned by `image.digest` (filled at release, see below), `image.tag` defaults to `appVersion`; port 8080; liveness/readiness `GET /healthz`; requests 10m/16Mi, limit 64Mi; `runAsNonRoot`, uid/gid 65532, `readOnlyRootFilesystem`, drop ALL, `allowPrivilegeEscalation: false`, `seccompProfile: RuntimeDefault`; topology spread by hostname (`whenUnsatisfiable: ScheduleAnyway`). |
| Service | on | port 80 → 8080; `ipFamilyPolicy: PreferDualStack`; `type` configurable; when `LoadBalancer`/`NodePort`, `externalTrafficPolicy: Local` (preserves the client address). |
| HTTPRoute | off | `gateway.networking.k8s.io/v1`; `httpRoute.parentRefs`, `httpRoute.hostnames`; one rule → Service. Only v1 Standard fields (works with Gateway API ≥ v1.0; owner runs v1.7 on Cilium). |
| Ingress | off | `networking.k8s.io/v1`; `className`, hosts, TLS. |
| PodDisruptionBudget | off | `minAvailable: 1`. |

Values: `trustedProxies` (string → `TRUSTED_PROXIES`; unset = binary default `private,cloudflare`), `listenAddr` not exposed (fixed 8080), `resources`, `nodeSelector`, `tolerations`, `affinity`, `podAnnotations`. `values.yaml` comments explain that with Cilium Gateway (or any proxy) whose addresses are public (e.g. public IPv6 node/pod CIDRs) those CIDRs must be added to `trustedProxies`.

No HPA, ServiceMonitor, NetworkPolicy.

### Versioning: release-please replaces release-plz

- `googleapis/release-please-action` **v5.0.0** (bundles release-please 17.6.0), pinned by commit SHA.
- One `rust` package at `.`; `include-component-in-tag: false`; `extra-files: [{type: generic, path: charts/ip/Chart.yaml}]`. `Chart.yaml` carries `version: X # x-release-please-version` and `appVersion: "X" # x-release-please-version`. Not the `helm` type (bumps `version` only) and not `linked-versions` (duplicate-tag conflict).
- `.release-please-manifest.json`: `{".": "0.1.0"}`. No bootstrap SHA: the existing `v0.1.0` release is the baseline.
- Remove `## [Unreleased]` from `CHANGELOG.md` (release-please would insert above it).
- Release PR bumps `Cargo.toml`, `Cargo.lock`, `CHANGELOG.md`, `Chart.yaml` (`version`, `appVersion`). Merging it creates tag `vX.Y.Z` + GitHub Release. Only `feat`/`fix`/breaking commits open a release PR. Adding the chart is a `feat` → next release **v0.2.0**.
- Remove `release-plz.toml`; close PR #2 and delete its branch (owner confirms).

### Release workflow (`release.yml`, on push to `master`)

`release-please` (outputs `release_created`, `tag_name`, `version`) → if released: `test` → `image` (6 platforms, push by digest, smoke) → `publish` (manifest list `:X.Y.Z` + `:sha-<short>`, outputs the index digest) → `chart`:

1. `helm lint`; write the index digest into `image.digest` in `values.yaml`; `helm package charts/ip` (version comes from `Chart.yaml`; fail if it differs from the release version).
2. OCI: `helm registry login ghcr.io` with `GITHUB_TOKEN`; `helm push ip-X.Y.Z.tgz oci://ghcr.io/cheebun/charts` → `ghcr.io/cheebun/charts/ip:X.Y.Z`.
3. HTTP repo: `gh release upload vX.Y.Z ip-X.Y.Z.tgz`; on branch `gh-pages`: `helm repo index --merge index.yaml --url https://github.com/cheebun/ip/releases/download/vX.Y.Z .` restricted to the new package, commit `index.yaml`, push. No chart-releaser (it would add its own `ip-X.Y.Z` tags/releases).
4. Job summary: chart OCI reference + digest, repo URL.

Permissions per job: `contents: write` (release upload, gh-pages push), `packages: write`. Same-workflow chaining because `GITHUB_TOKEN`-created tags do not trigger other workflows.

### CI (`ci.yml`)

New job `chart`: `helm lint`; `helm template` for defaults and for each toggle (`httpRoute`, `ingress`, `podDisruptionBudget`, `service.type=LoadBalancer`) — assert key fields with `grep`; kind cluster install of the chart built from the CI image (`kind load`), wait for rollout, `kubectl port-forward` + `curl /healthz` = `ok` and `/` = `127.0.0.1`.

### One-time repo setup (owner confirms exact commands)

- Create orphan branch `gh-pages` with an empty `index.yaml` (`apiVersion: v1`, `entries: {}`).
- Enable Pages: `POST /repos/cheebun/ip/pages` with `source.branch=gh-pages`, `source.path=/`.
- If `ghcr.io/cheebun/charts/ip` is created private, owner flips it public once (docs say new packages are private; `ghcr.io/cheebun/ip` nevertheless came out public).

## Tech Stack (verified 2026-12-04, `releases/latest` on GitHub)

| Item | Version |
|---|---|
| Helm | v4.3.2 (2026-11-13) |
| azure/setup-helm | v5.1.0 (2026-11-09) |
| kind | v0.33.0 (2026-08-26), node `kindest/node:v1.37.0` |
| helm/kind-action | v1.15.2 (2026-11-04) |
| release-please-action | v5.0.0 (`45996ed1f6d02564a971a2fa1b5860e934307cf7`), release-please 17.6.0 |

Commit SHAs for the other actions are resolved when the workflows are written.

## Success Criteria

1. CI `chart` job green: lint, every template variant, kind install with working `/healthz` and `/`.
2. Pushing the chart to `master` opens a release-please PR `chore(master): release 0.2.0` (or equivalent) that bumps all five files; PR #2 is closed; no release happens before the merge.
3. After the owner merges: tag `v0.2.0`, image `ghcr.io/cheebun/ip:0.2.0` (6 platforms, smoke-tested), chart `oci://ghcr.io/cheebun/charts/ip:0.2.0` and `https://cheebun.github.io/ip/index.yaml` listing `ip 0.2.0` whose `values.yaml` pins the `0.2.0` image digest.
4. Anonymous `helm pull` works from both sources and `helm template` of the pulled chart shows `image: ghcr.io/cheebun/ip@sha256:<0.2.0 index digest>`.
5. README gains an "Install with Helm" section (both commands, key values, Cilium Gateway / HTTPRoute example, `trustedProxies` note).

## Boundaries (deltas)

- **Always:** chart and image share one version; chart default image is pinned by digest; only Gateway API v1 Standard fields.
- **Ask first:** creating `gh-pages`, enabling Pages, closing PR #2, changing package visibility.
- **Never:** a second tag scheme for the chart; `latest` chart or image tags; releasing without a merged release PR.

## Out of Scope

Chart signing/provenance, Artifact Hub listing, HPA, ServiceMonitor, NetworkPolicy, independent chart versioning, the owner's stage 9 deployment (cluster repo; verify Cilium version there).
