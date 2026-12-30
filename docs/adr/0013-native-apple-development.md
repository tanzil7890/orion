# 0013 — Local Flash development on Apple Silicon

Status — accepted for development. [Physical M3 evidence](../benchmarks/flash-apple.md)
covers the local command and process-local rewind.

The Linux worker depends on a kernel device, namespaces, systemd, cgroup v2 and
AppArmor. A Mac cannot provide those guarantees. Reuse the pinned open source
SDK's native Apple backend and the same freestanding guest source. Resolve the
smaller host graph separately, audit the graph and verify a distinct ARM64 ELF
digest. The developer host stays outside all service and release builds.

One local process holds the hypervisor entitlement. The check signs that
executable ad hoc, reads back its sole entitlement, suppresses guest printing
and passes one bounded module on stdin. Host paths, API credentials, brokers,
network adapters and persistent snapshots are absent from the guest interface.
The launcher starts the host with a minimal environment in a temporary directory
and bounds its lifetime. Only trusted developer fixtures are in scope. No
customer traffic or production security claim is authorized.

The same state, refresh, fuel and Wasm assertions run on Linux KVM. A native
build or refusal on a virtual Mac cannot substitute for physical execution.
The local benchmark uses the same verified image, signature and worker
limits. A bounded timing record and one release byte let the launcher
measure exit through process reaping without exporting VM state.
Keep Linux qualification for all Linux releases. Do not import snapshots from
another host type. Removing the local recipes and Apple build graph disables this
path without a protocol, storage or deployment migration.
