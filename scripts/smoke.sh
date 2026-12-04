#!/usr/bin/env bash
# Usage: scripts/smoke.sh <image> <platform>
# Runs the image (under QEMU for foreign platforms) and checks /healthz, /, user and arch.
set -euo pipefail

if [[ $# -ne 2 ]]; then
  echo "usage: $0 <image> <platform>" >&2
  exit 2
fi
image=$1
platform=$2
port=18080
base="http://127.0.0.1:$port"

fail() {
  echo "FAIL: $*" >&2
  exit 1
}

# No --rm: a crashed container must stay around so its logs can be printed.
cid=$(docker run -d --platform "$platform" --network host -e LISTEN_ADDR="[::]:$port" "$image")
cleanup() {
  local status=$?
  if [[ $status -ne 0 ]]; then
    echo "--- container logs ---" >&2
    docker logs "$cid" >&2 || true
  fi
  docker rm -f "$cid" >/dev/null || true
  exit "$status"
}
trap cleanup EXIT

# QEMU startup can be slow.
for ((i = 0; i < 90; i++)); do
  if curl -fsS --max-time 2 "$base/healthz" >/dev/null 2>&1; then
    break
  fi
  if [[ $(docker inspect -f '{{.State.Running}}' "$cid") != true ]]; then
    fail "container exited before becoming healthy"
  fi
  sleep 1
done

health=$(curl -fsS --max-time 5 "$base/healthz") || fail "/healthz not reachable within 90 s"
[[ $health == ok ]] || fail "/healthz body: '$health', want 'ok'"

ip=$(curl -fsS --max-time 5 "$base/")
[[ $ip == 127.0.0.1 ]] || fail "/ body: '$ip', want '127.0.0.1'"

# Loopback peer is trusted by default, so its X-Forwarded-For is honoured.
fwd=$(curl -fsS --max-time 5 -H 'X-Forwarded-For: 203.0.113.9' "$base/")
[[ $fwd == 203.0.113.9 ]] || fail "/ via XFF body: '$fwd', want '203.0.113.9'"

# Loopback is trusted, so a PROXY v1 header sets the client. The body is the last line.
exec 3<>"/dev/tcp/127.0.0.1/$port"
printf 'PROXY TCP4 203.0.113.8 127.0.0.1 1234 %s\r\nGET / HTTP/1.0\r\n\r\n' "$port" >&3
proxied=
while IFS= read -r -t 5 line <&3; do proxied=$line; done
exec 3<&-
[[ $proxied == 203.0.113.8 ]] || fail "/ via PROXY v1 body: '$proxied', want '203.0.113.8'"

user=$(docker image inspect -f '{{.Config.User}}' "$image")
case $user in
  65532:65532 | 65532 | nonroot | nonroot:nonroot) ;;
  *) fail "image user: '$user', want 65532" ;;
esac

IFS=/ read -r _ want_arch want_variant <<<"$platform"
read -r arch variant < <(docker image inspect -f '{{.Architecture}} {{.Variant}}' "$image")
[[ $arch == "$want_arch" ]] || fail "image arch: '$arch', want '$want_arch'"
if [[ -n ${want_variant:-} && ${variant:-} != "$want_variant" ]]; then
  fail "image variant: '${variant:-}', want '$want_variant'"
fi

echo "smoke ok: $image $platform (user $user)"
