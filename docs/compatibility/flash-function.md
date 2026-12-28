# Orion Flash qualification

Only the checked-in echo guest is supported by the probe. The Linux service
embeds this guest at build time. It has no guest upload, arbitrary code,
process, filesystem, browser, network, token, external service or shell API.
The original local HTTP service only offers the modeled lifecycle.

## Build and run

1. From a clean checkout review [ADR 0009](../adr/0009-flash-version-pinning.md)
   and [the release pin](../../third_party/upstreams.lock). The public source
   record resolves the upstream repository and the SDK package prefix. The
   release is 0.20.0, declared Apache-2.0. Keep all upstream attribution.
2. Run `cargo test --locked -p orion-runtime-flash` to check framing and version
   rejection without requiring a hypervisor. Use `just production-check` to
   verify that the probe stays out of the control and node dependency graphs.
3. On Linux x86-64 install the separate probe toolchain with
   `rustup toolchain install 1.95.0 --profile minimal --target x86_64-unknown-none`.
   Run `python3 tests/conformance/runtime/flash/build.py`. This requires the
   SDK registry, the public source metadata endpoint, a native linker and
   a C toolchain. For an already populated offline Cargo cache, supply
   `--cache` with the absolute registry archive directory.
4. The builder verifies the original archives, license and source revision,
   starts with the two published locks and applies five exact consumer
   pins from Orion's reviewed Cargo lock. Those changes remove four yanked
   versions and update the JSON dependency implicated in RUSTSEC-2026-0649,
   RUSTSEC-2026-0650 and RUSTSEC-2026-0659. Original SDK archives remain
   unchanged. Both resolved graphs must match their SHA-256 digests. CI
   checks advisories, sources, licenses and dependency policy before the
   frozen build. It normalizes build paths and checks
   the guest ELF against [the expected digests](../../third_party/checksums/flash.sha256).
   Inspect the generated manifests, metadata and logs under `target/flash`.
   Never run the guest ELF as a host program.
5. Use the Flash job in the isolated Linux workflow for hardware testing.
   It first runs without the device and requires refusal with exit code 3.
   A separate transient non-root service gets only the KVM device, a minimal
   root, private namespaces, no IP sockets, no privileges, a syscall filter,
   384 MiB memory, zero swap, 32 tasks and a 15-second service lifetime.
   Its device access ends with the unit. The job checks both cgroups are gone
   and runs the development harness again.

## Wire contract and evidence

The fixture takes a byte vector containing version 1, a one-byte payload
length and 1–128 bytes. It prepends a little-endian 32-bit call counter to
the original frame. Unknown versions, empty data, invalid lengths and
oversize inputs return the empty rejection marker without changing state.
The host validates the counter and every returned byte. A 134-byte response
is the largest accepted result. This is validation after the SDK returns.
A general output-stream limiter and per-call preemption remain open.

[Audited KVM evidence](https://github.com/tanzil7890/orion/actions/runs/52266108869/job/161631423113)
shows two stateful calls, a second instance made from a clean in-memory
template, independent counters and explicit rewind. The first instance
produced 1, 2, 3, then 1 after reset. The second produced 1 then 2.
This does not qualify durable snapshots, independent entropy, arbitrary
workloads, a multi-tenant service or a latency target.

## Next integration

Use the runner's authenticated channel, confirmed lease and single-use slot
for a separately qualified Flash service. Keep its identity distinct from
the fixture and only expose KVM to the approved service. Implement the
runtime trait with stable errors, deadline interrupt, cancellation, bounded
output and crash recovery. Test trap, loop, flood, malformed data and
unavailable capabilities before enabling any routing. Qualify clone entropy
and long-cycle cleanup before collecting benchmarks. Keep ordinary node
admission closed until those gates are reviewed.
