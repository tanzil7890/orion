# 0019. Issue short-lived signed execution routes

## Scope and decision

A ready, [managed Flash VM](0032-managed-checkpoint-handoff.md) needs to
serve calls through controller restarts. Sending each call to PostgreSQL
would couple execution to metadata availability. Giving an edge a long-lived
authorization would let stale assignments outlive changes in authority.

Use two independently signed messages. The controller authenticates the
caller and authorizes exec for one scope and policy. In the private Linux
qualification this is the preconfigured account 60977 and operator-approved
policy on one enrolled node. Only the scheduler can obtain the
[issue window](../../crates/orion-store/src/leases/route.rs). It locks the
exact lease and requires confirmed readiness, a healthy enrolled node,
matching generation and no pending or uncertain renewal. The window closes
at the earliest of ten seconds, inventory expiry and three seconds before
lease expiry. The final margin covers command transit and local shutdown.

The controller signs with a dedicated Ed25519 key. Each envelope encodes a
64-byte signature followed by the signed bytes in lowercase hex, up to 3,072
characters total. The signed bytes start with a big-endian u32 key ID and
a zero-terminated domain, then the original UTF-8 JSON. Verify those bytes
before deserialization. Reject unknown fields, invalid times, keys, domains,
actions and audiences. Keep the existing protobuf field numbers. The
[additive schemas](../../api/proto/orion/v1/routing.proto) describe the
records. The private socket protocol uses length-prefixed JSON.

- `orion.route.exec.v1` binds a unique token ID, subject, issuer, audience,
  exec action, validity window and exact assignment including the policy
  hash. Both hops verify it on every frame. This credential never grants
  lifecycle, credential, file or broker operations.
- `orion.route.directory.v1` binds the same assignment and a validity window
  to a complete positive or revoked record. The controller pushes to the
  node, then the edge. A cold edge may fetch that signed record from its
  pinned node. A client cannot supply an address or install a record.

## Consequences

An edge is disposable. The node owns bounded ordered replay, requires the
same subject, assignment and private cursor, and independently validates
the live worker before dispatch and before returning output. A lost reply
may hide an effect. Reconnect by cursor. Never automatically repeat a start.
See [the protocol and limits](../architecture/data-plane-routing.md).

Stop issuance before revoking. Retain high-water marks for at least a full
grant lifetime. A revocation wins against any positive record at the same
revision. Unreachable replicas can use previous authority for at most the
remaining signed window, assuming the trusted same-host clock. Check wall
time against elapsed time including Linux suspend. Refuse a rollback over
100 ms and never extend a grant on smaller backward steps. The worker's
own lease still applies. After process loss, restore trusted clock and key
configuration before admitting calls. The fixture pins one public key.
For rotation provision overlapping verifier keys first, switch issuance
to a higher ID and retire the old key after outstanding windows close.
Emergency replacement requires draining affected instances and stopping
issuance. No distributed key service or cross-host transport is qualified.

The edge process has no database, VM or controller dependency. Peer UIDs
and protected paths restrict each local channel. Production serving stays
disabled. To roll back, stop issuing, revoke and
[drain](../operations/edge-drain.md), then remove the debug service.
No migration or change to durable VM state is required.
