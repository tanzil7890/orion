#!/usr/bin/env bash
# Independently reproduce the pinned Linux guest on a disposable builder.
set -euo pipefail
test "${RUNNER_ENVIRONMENT:-}" = github-hosted
test "$(id -u)" != 0
test "$(uname -sm)" = 'Linux x86_64'
root=$(mktemp -d /var/tmp/orion-build.XXXXXXXX)
result=$(mktemp target/flash/rebuild.XXXXXXXX)
trap 'rm -rf "$root"; rm -f "$result"' EXIT
umask 022
python3 -I tests/integration/image-build/hermetic.py "$root"
compiler=$(rustup which --toolchain 1.95.0 rustc)
tools=$(dirname "$(dirname "$compiler")")
test -x "$tools/bin/cargo"
mkdir -p "$root"/{tmp,work,dev,proc,sys,etc,run,var/tmp,usr/bin,usr/lib,toolchain}
ln -s usr/bin "$root/bin"
ln -s usr/lib "$root/lib"
ln -s usr/lib64 "$root/lib64"
# Expose only the pinned compiler and the distribution's linker and runtime.
# No checkout, /etc, credentials, expanded dependencies or Docker socket.
mounts=(-p "BindReadOnlyPaths=$tools:/toolchain")
for path in /usr/lib/{x86_64-linux-gnu,gcc,bfd-plugins} /usr/libexec/gcc /usr/lib64; do
    if [[ -d "$path" ]]; then
        mkdir -p "$root$path"
        mounts+=(-p "BindReadOnlyPaths=$path")
    fi
done
for tool in sh env mkdir cp cat cc as ld; do
    mounts+=(-p "BindReadOnlyPaths=$(realpath "/usr/bin/$tool"):/usr/bin/$tool")
done
chmod 0755 "$root"
sudo -n systemd-run --unit=orion-guest-build.service --service-type=exec --quiet --collect --wait --pipe \
    --uid=nobody --gid=nogroup -p "RootDirectory=$root" -p MountAPIVFS=yes \
    -p PrivatePIDs=yes -p PrivateDevices=yes -p PrivateNetwork=yes -p PrivateIPC=yes \
    -p NoNewPrivileges=yes -p CapabilityBoundingSet= -p ProtectHome=yes \
    -p ProtectSystem=strict -p ProtectControlGroups=strict -p ProtectProc=invisible \
    -p ProtectKernelModules=yes -p ProtectKernelTunables=yes -p ProtectKernelLogs=yes \
    -p RestrictSUIDSGID=yes -p RestrictNamespaces=yes -p RestrictAddressFamilies=AF_UNIX \
    -p SystemCallArchitectures=native -p SystemCallFilter=@system-service \
    -p 'TemporaryFileSystem=/tmp:size=64M,mode=1777,nosuid,nodev,noexec' \
    -p 'TemporaryFileSystem=/work:size=1G,mode=1777,nosuid,nodev' \
    -p LimitCORE=0 -p MemoryMax=2G -p MemorySwapMax=0 -p TasksMax=128 -p CPUQuota=200% \
    -p LimitNOFILE=512 -p KillMode=control-group -p RuntimeMaxSec=240s -p TimeoutStopSec=2s \
    "${mounts[@]}" /usr/bin/env -i PATH=/toolchain/bin:/usr/bin HOME=/work CARGO_HOME=/work/cargo \
    LD_LIBRARY_PATH=/toolchain/lib \
    /bin/sh /build.sh </dev/null | head -c 1572865 >"$result"
test -s "$result"
test "$(stat -c %s "$result")" -le 1572864
cmp -s "$result" target/flash/guest/target/x86_64-unknown-none/release/orion-flash-guest
digest=$(sha256sum "$result" | cut -d' ' -f1)
grep -Fxq "$digest  guest/orion-flash-guest" third_party/checksums/flash.sha256
echo "PASS hermetic offline Flash guest reproduced pinned SHA-256 $digest"
