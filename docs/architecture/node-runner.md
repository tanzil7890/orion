# Node and runner transport

Version 1 uses a four-byte big-endian size followed by one strict JSON
envelope, capped at 8 KiB. The descriptor accepts only a built-in development
fixture and deny-all policy. Host paths, descriptors, arbitrary code, tenant
secrets, network destinations and guest byte streams are outside the schema.
No remote transport is supported. Internal protobuf descriptors describe
future integration types. The local codec is implemented in orion-protocol.

On Linux, verify the expected peer PID and UID before reading frames. Use
absolute deadlines for each exchange. The first exchange negotiates a version.
Activation is once per process. Each subsequent request carries a matching
organization, project, sandbox, generation, fence, monotonic sequence number
and request ID. One outstanding command bounds backpressure. A bad frame,
unexpected reply, timeout or disconnect retires the connection. Never replay
a dispatched effect on a new channel. Cancellation can only be confirmed
before execution. An already sent synchronous action can have unknown outcome.

Run `cargo test --locked -p orion-protocol` for fragmented reads, truncation,
invalid lengths and UTF-8, unknown fields, deterministic malformed frames,
response mismatches, ownership checks and socket timeouts.

## Isolated activation

After Hello, isolated services accept only ActivateIsolated. Its profile
binds a built-in fixture manifest, deny-all policy, two SHA-256 digests,
100 millicores, 64 MiB and an empty endpoint array. Receivers compare the
complete profile. These digests identify constant descriptors, not executable
artifacts. Both peers use the same host monotonic clock and subtract a 25 ms
shutdown reserve from absolute expiry. The legacy harness rejects this
variant, and the isolated runner rejects legacy activation.

The privileged setup and fixed slots are specified in
[ADR 0008](../adr/0008-one-sandbox-per-runner.md). A malformed hello
response quarantines its slot without dispatch. An ambiguous mutation
retires the connection and holds ownership until recovery. Normal shutdown
releases the channel, service group and journal in that order.

## Separate Flash profiles

The preceding protocol describes the fixture. Flash uses a separate typed
channel and requires an exact image and lock identity. The v2 profile
adds a detached signature for each request and a second authenticated
worker-to-broker socket. The tenant-empty VM receives bounded bytecode.
The broker handles explicit host operations outside the VM. Checkpoint
bytes use a bounded binary transfer only after authorization. See
[the broker decision](../adr/0011-host-capability-brokers.md) and
[restore rules](../adr/0012-secret-exposure-and-checkpoint-eligibility.md).
