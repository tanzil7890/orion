# 0009 · Qualify Orion Flash independently of the control plane

[ADR 0010](0010-flash-qualification.md) extends the initial probe to the qualification API.

Start with a fixed x86-64 guest and a single KVM backend. Use the original
published host and guest SDK archives matching one release commit.
[The source record](../../third_party/upstreams.lock) uses a stable public
repository ID, upstream commit, registry release IDs, license and SHA-256
digests. Inspect that public identity for upstream ownership. The builder
uses ordinary Cargo aliases, retains original package metadata and verifies
both complete dependency graphs before compiling. Exact transitive updates
come from the reviewed project lock. Update the registry checksums and run
both policy scans when that selection changes. Upstream code remains
outside the product workspace and keeps its original attribution. No SDK
or guest binary is distributed. Redistribution requires license and notice
review.

Keep the Rust 1.95.0 probe toolchain in its own temporary workspaces. The
main toolchain and application dependencies are unchanged. The build embeds
a single guest. It accepts no guest file, tenant request, external payload
or runtime selector. Initial approval is limited to a disposable CI service.
The default node and control builds must exclude the qualification adapter.

A version, checksum, device, boot or response failure blocks qualification.
There is no software emulation path. Test explicit rewind and independent
counters in memory. No snapshot portability, entropy, durability, isolation
for arbitrary code or performance guarantee follows from these checks.

Roll back by skipping the probe, discarding the VM and using the original
development harness. A new release needs a fresh dependency review, both
lock digests and the full qualification suite.
