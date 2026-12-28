# Flash reference host · December 28, 2026

[GitHub Actions job](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662237005) · [Harness commit](https://github.com/tanzil7890/orion/commit/77770c4ac755ca8b8f65be773e367ed68c17cce6) · [Results](flash-baseline.md)

| Field | Observation |
| --- | --- |
| Runner | GitHub-hosted Ubuntu 26.04 x86-64, image revision 20261214.36.1 |
| Kernel and host | Linux 7.0.0-1024-azure under Microsoft virtualization, nested KVM |
| CPU | Intel Xeon Platinum 8573C, 4 logical CPUs, 2 threads per core, 1 socket, 1 NUMA node |
| Microcode | VM reported `0xffffffff`. Physical revision unavailable. |
| Memory | 16,365,588 KiB visible in the VM |
| Checkout | ext4 on `/dev/nvme0n1p1` |
| Staging | tmpfs under `/run`, 346,160-byte guest ELF embedded in release host |
| Host and guest | SDK 0.20.0, Rust 1.95.0, Linux KVM host and `x86_64-unknown-none` guest |
| CPU and memory per worker | cgroup v2, one CPU equivalent, 384 MiB RAM, zero swap, 32 tasks, 128 descriptors |
| Service profile | Two fixed private-PID systemd services, separate UIDs, private network, AppArmor, seccomp, 16 MB/s read and write ceilings |
| Benchmark profile | Separate transient service, same CPU, RAM and task ceilings, 480-second deadline, no control socket or HTTP overhead |
| Workload | 17 real warm acquisitions including 12 loopback lifecycle samples, one separate sequential harness with 64 warm-ups and 3 × 7,000 cycles |

The workflow pins the Ubuntu release. GitHub selects the image patch,
processor, VM SKU and physical host. Region and SKU were unavailable.
Keep the logged revision and processor with each run. A release-level
comparison needs a controlled host and workload.

## Build identifiers

The [source pin](../../third_party/upstreams.lock) includes the upstream
commit, archive identities and license. The [consumer digests](../../third_party/checksums/flash.sha256)
cover the locks and guest. The recorded host executable digest identifies
this build only.

| Object | SHA-256 |
| --- | --- |
| Host lock | `4042516a81cf38ec48450c67417fa6b6fcbe1858cfc5ce0efd16aeba845b6b7e` |
| Guest lock | `da8f70d5198cc81dbe9f22f0b6a67c6948bc8cc43c0a2a1ecc74ebb42aada3be` |
| Guest | `02bea21b4055c63e082736c8937d723d26ccef86cbdea0d507795625ad103c68` |
| Host | `24d20ae26ca235d80e2a9da6242584fc009428cfbfa7ed50625b05ea9c001a18` |
