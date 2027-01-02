#!/usr/bin/env bash
# Disposable private development worker. Only generated OCI fixtures and
# six fixed, trusted evidence files are staged. Never mount a checkout.
set -euo pipefail
test "${RUNNER_ENVIRONMENT:-}" = github-hosted
test "${GITHUB_REPOSITORY:-}" = tanzil7890/orion
test "$(uname -sm)" = "Linux x86_64"
test "$(id -u)" != 0
test "$(git rev-parse HEAD)" = "$GITHUB_SHA"
base=target/flash
worker=target/debug/orion-builder
work=$(mktemp -d /var/tmp/orion-image.XXXXXXXX)
trap 'rm -rf "$work"' EXIT
umask 077
root="$work/root"
mkdir -p "$root"/{proc,sys,dev,tmp,run,var/tmp,etc}
touch "$root/orion-build-root"
install -m 0555 "$worker" "$root/builder"
while read -r lib; do
  case "$lib" in
    /lib/*|/lib64/*|/usr/lib/*) install -D -m 0555 "$lib" "$root$lib" ;;
    *) exit 1 ;;
  esac
done < <(ldd "$worker" | awk '{for(i=1;i<=NF;i++) if($i ~ /^\//)print $i}')
chmod -R a+rX "$root"
run_worker() {
  local role="$1" inputs="$2"
  shift 2
  chmod -R a+rX "$inputs"
  sudo -n systemd-run --unit="orion-image-$role.service" --service-type=exec --quiet --collect --wait --pipe \
    --uid=nobody --gid=nogroup -p "RootDirectory=$root" -p MountAPIVFS=yes \
    -p "BindReadOnlyPaths=$inputs:/inputs" -p PrivatePIDs=yes -p PrivateDevices=yes \
    -p PrivateNetwork=yes -p PrivateIPC=yes -p NoNewPrivileges=yes -p CapabilityBoundingSet= \
    -p ProtectHome=yes -p ProtectSystem=strict -p ProtectControlGroups=strict -p ProtectProc=invisible \
    -p ProtectKernelModules=yes -p ProtectKernelTunables=yes -p ProtectKernelLogs=yes \
    -p RestrictSUIDSGID=yes -p RestrictNamespaces=yes -p RestrictAddressFamilies=AF_UNIX \
    -p SystemCallArchitectures=native -p SystemCallFilter=@system-service -p LimitCORE=0 -p LimitFSIZE=16384 \
    -p MemoryMax=384M -p MemorySwapMax=0 -p TasksMax=8 -p CPUQuota=100% -p LimitNOFILE=64 \
    -p KillMode=control-group -p RuntimeMaxSec=20s -p TimeoutStopSec=2s \
    /builder "$@" </dev/null
}

fixture=tests/security/malicious-image/layout.py
digest=$(python3 -I "$fixture" "$work/valid")
python3 -I "$fixture" "$work/bad" --malicious >/dev/null
run_worker tagged "$work/valid" inspect orion.test/example:v1 amd64 >"$work/tag"
run_worker pinned "$work/valid" inspect "$digest" amd64 >"$work/pin"
cmp "$work/tag" "$work/pin"
python3 -I - "$work/tag" "$digest" <<'PY'
import json, sys
with open(sys.argv[1]) as source:
    info = json.load(source)
if info["manifest"] != sys.argv[2] or len(info["layers"]) != 1:
    raise SystemExit("Incorrect OCI manifest")
PY
if run_worker traversal "$work/bad" inspect orion.test/example:v1 amd64 >"$work/out" 2>"$work/err"; then
  exit 1
fi
test ! -s "$work/out"
grep -Fxq 'Builder refused Forbidden' "$work/err"
echo 'PASS isolated OCI tag, pinned digest and malicious layer refusal'

install -m 0600 "$base/guest/target/x86_64-unknown-none/release/orion-flash-guest" "$base/guest.elf"
mkdir "$work/bundle"
for name in guest.elf warm.snapshot sbom.json compatibility.json provenance.json vulnerabilities.json; do
  install -m 0444 "$base/$name" "$work/bundle/$name"
done
org=org_018f7465-04d4-7000-8000-000000000002
project=prj_018f7465-04d4-7000-8000-000000000001
host="sha256:$(sha256sum "$base/host/target/release/orion-flash-host" | cut -d' ' -f1)"
selection=("$org" "$project" flash-v2 1 "$GITHUB_SHA" "$host")
rm "$work/bundle/compatibility.json"
printf '{}' >"$work/bundle/compatibility.json"
if run_worker tamper "$work/bundle" assemble "${selection[@]}" >"$work/out" 2>"$work/err"; then
  exit 1
fi
test ! -s "$work/out"
grep -Fxq 'Builder refused IncompatibleTemplate' "$work/err"
install -m 0444 "$base/compatibility.json" "$work/bundle/compatibility.json"
run_worker assemble "$work/bundle" assemble "${selection[@]}" | head -c 16385 >"$work/revision"
test -s "$work/revision"
test "$(stat -c %s "$work/revision")" -le 16384

# The issuer has separate dependencies, no registry parser, and no user key.
# Fail before creating credentials if the worker modifies a single byte.
publish() {
  env -i RUNNER_ENVIRONMENT=github-hosted target/debug/orion-publish "${selection[@]}"
}
printf 'altered' >"$base/candidate.json"
if publish >"$work/out" 2>"$work/err"; then exit 1; fi
grep -Fxq 'Error: IncompatibleTemplate' "$work/err"
test ! -s "$work/out"
test ! -e "$base/public.hex"
test ! -e "$base/template.json"
install -m 0600 "$work/revision" "$base/candidate.json"
revision=$(publish)
target/debug/image-inspector "$org" "$project" "$revision" "$base/public.hex" "$base/template.json"
echo "PASS isolated builder and independent signed revision $revision"
