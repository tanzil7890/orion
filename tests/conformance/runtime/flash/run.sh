#!/usr/bin/env bash
# Disposable hosted runner only. The embedded guest has no input from CI.
set -euo pipefail
test "${RUNNER_ENVIRONMENT:-}" = github-hosted
test "$(id -u)" != 0
test -c /dev/kvm
probe=target/flash/host/target/release/orion-flash-host
root=/run/orion-flash-test
qualify() {
  local unit="$1" runtime=15s
  local -a args=()
  if [[ "$unit" == orion-flash-bench.service ]]; then
    runtime=480s
    args=(benchmark)
  fi
  shift
  sudo -n systemd-run --unit="$unit" --service-type=exec --quiet --collect --wait --pipe \
    --uid=nobody --gid=nogroup -p "RootDirectory=$root" -p MountAPIVFS=yes \
    -p PrivatePIDs=yes -p PrivateDevices=yes -p PrivateNetwork=yes -p PrivateIPC=yes \
    -p NoNewPrivileges=yes -p CapabilityBoundingSet= -p ProtectHome=yes \
    -p ProtectSystem=strict -p ProtectControlGroups=strict -p ProtectProc=invisible \
    -p ProtectKernelModules=yes -p ProtectKernelTunables=yes -p ProtectKernelLogs=yes \
    -p RestrictSUIDSGID=yes -p RestrictNamespaces=yes -p RestrictAddressFamilies=AF_UNIX \
    -p SystemCallArchitectures=native -p SystemCallFilter=@system-service \
    -p 'TemporaryFileSystem=/tmp:size=64M,mode=1777,noexec,nosuid,nodev' -p LimitCORE=0 \
    -p MemoryMax=384M -p MemorySwapMax=0 -p TasksMax=32 -p CPUQuota=100% \
    -p LimitNOFILE=128 -p KillMode=control-group -p "RuntimeMaxSec=$runtime" -p TimeoutStopSec=2s \
    "$@" /probe "${args[@]}"
}

if [[ "${1:-}" != --measure ]]; then
  sudo -n mkdir -m 0755 "$root"
  sudo -n install -m 0555 "$probe" "$root/probe"
  while read -r lib; do
    case "$lib" in
      /lib/*|/lib64/*|/usr/lib/*) sudo -n install -D -m 0555 "$lib" "$root$lib" ;;
      *) exit 1 ;;
    esac
  done < <(ldd "$probe" | awk '{for(i=1;i<=NF;i++) if($i ~ /^\//)print $i}')
  sudo -n mkdir -p "$root"/{etc,dev,proc,sys,run,tmp,usr,var}
  status=0
  denied=$(qualify orion-flash-denied.service 2>&1) || status=$?
  if [[ "$status" != 3 || "$denied" != *"Flash probe refused Device"* ]]; then
    echo "$denied"
    exit 1
  fi
  echo "PASS Flash refuses missing KVM without fallback"
  qualify orion-flash-probe.service -p SupplementaryGroups=kvm \
    -p BindPaths=/dev/kvm -p 'DeviceAllow=/dev/kvm rw'
  for unit in orion-flash-{denied,probe}.service; do
    for _ in {1..50}; do
      test -d "/sys/fs/cgroup/system.slice/$unit" || break
      sleep 0.05
    done
    test ! -e "/sys/fs/cgroup/system.slice/$unit"
  done
  echo "PASS Flash service cgroups removed"
fi
if [[ "${1:-}" == --measure ]]; then
  sudo -n install -m 0444 target/flash/guest/target/x86_64-unknown-none/release/orion-flash-guest "$root/image"
  {
    uname -srm
    findmnt -n -o SOURCE,FSTYPE -T target/flash
    python3 tools/benchmark/stage_flash.py
    grep -m1 'model name' /proc/cpuinfo
    grep -m1 '^microcode' /proc/cpuinfo || echo 'microcode unavailable'
    lscpu | grep -E '^(CPU\(s\)|Thread|Socket|NUMA|Hypervisor)'
    echo "ORION_VIRT $(systemd-detect-virt || true)"
    findmnt -n -o SOURCE,FSTYPE /
    findmnt -n -o SOURCE,FSTYPE /run
    stat -c 'guest bytes %s' target/flash/guest/target/x86_64-unknown-none/release/orion-flash-guest
    echo "source $GITHUB_SHA runner ${ImageOS:-unspecified} ${ImageVersion:-unspecified}"
    sha256sum "$probe"
    grep 'MemTotal' /proc/meminfo
    cat third_party/checksums/flash.sha256
    qualify orion-flash-bench.service -p SupplementaryGroups=kvm \
      -p BindPaths=/dev/kvm -p 'DeviceAllow=/dev/kvm rw'
  } | tee target/flash/measurements.log
  sudo -n rm "$root/image"
  for _ in {1..50}; do
    test -d /sys/fs/cgroup/system.slice/orion-flash-bench.service || break
    sleep .05
  done
  test ! -e /sys/fs/cgroup/system.slice/orion-flash-bench.service
  python3 tools/benchmark/flash.py target/flash/measurements.log
fi
