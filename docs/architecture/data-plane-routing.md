# Direct execution on a ready Flash VM

Milestone 7 targets one enrolled Linux KVM node, one managed Flash v2
slot and a replaceable edge process in region `local`. The disposable
qualification host runs all three. The edge needs a Linux debug build
with `dev-edge` and the [restricted service unit](../../deploy/systemd/orion-edge.service).
Production serving remains disabled. There is no public listener, remote
transport, multi-host failover or integration with the modeled HTTP API.

## Private channels

Each socket uses mode 0660 in a service-owned mode-2750 directory.
The receiving service checks Linux peer
credentials before decoding a request. The edge pins the node identity
and socket. A client cannot supply an endpoint.

| Caller (UID) | Receiver (UID) | Unix socket | Purpose |
| --- | --- | --- | --- |
| Controller (60974) | Node (60970) | `/run/orion-managed/node.sock` | Activation, signed directory updates and inspection |
| Controller (60974) | Edge (60976) | `/run/orion-edge-admin/control.sock` | Directory pushes, drain and statistics |
| Preview client (60977) | Edge (60976) | `/run/orion-edge/exec.sock` | One execution frame and response per connection |
| Edge (60976) | Node (60970) | `/run/orion-route/node.sock` | Pooled lookup and execution |

## Where authority comes from

1. The [controller](../../services/orion-control/src/wiring/route.rs)
   supplies the authorized principal, scope, policy digest and expected
   lease. A [scheduler transaction](../../crates/orion-store/src/leases/route.rs)
   checks the exact ready assignment, successful activation and fresh node
   health. Pending or uncertain renewals block issuance. Expiry is the
   earliest of ten seconds from issue, node health expiry and three seconds
   before database lease expiry.
2. A dedicated Ed25519 key signs an exec-only token for `uid-60977` and
   a separate directory record. The controller sends the record to the
   node first, then the edge, and passes the token privately to the client.
   Both services verify every frame against pinned keys, issuer, audience,
   principal, region, time and the full binding. This binds the tenant,
   project, sandbox, operation, node, lease, resources, generation, fence,
   region, policy digest and resource version. The
   [verifier](../../crates/orion-crypto/src/route_token.rs) supports up
   to four overlapping keys. The fixture provisions one key with ID 1.
3. Each service caches up to 1,024 signed records by scope and sandbox.
   A hit needs no lookup. On a miss the edge permits one outstanding
   lookup to the pinned node for a still-valid signed record. An observed
   revocation or stale fence fails closed. Each record guards against
   rollback for at least the maximum token lifetime. Forwarding requires
   no controller, SQL or VM launch.
4. The [node](../../services/orion-edge/src/node.rs) rechecks the directory,
   policy and exact live lease, including generation and fence, even for
   replay. The existing managed runner enforces its own local deadline.
   Both hops recheck authority before releasing results. A refusal after
   dispatch leaves the guest effect uncertain.

## Bounded execution

The [private transport](../../services/orion-edge/src/transport/mod.rs)
uses a four-byte big-endian length and 1–8,192 bytes of JSON. The
[exec schema](../../api/proto/orion/v1/exec.proto) describes the events.
Four edge client workers share four node connections. Per-frame token
buckets cover principal, project, sandbox and start or continuation class.
The service rejects excess work with `resource_exhausted`.

One session invokes one component. `read`, `increment`, `identity` and
`fail` dispatch on start. `echo` waits for final stdin, with 1–128 UTF-8
bytes total. Timeouts are 10–3,000 ms including the stdin wait, subject
to remaining authority. There is no shell, PTY, signal, filesystem,
network, arbitrary module upload or lifecycle command on this path.

The node buffers the bounded result and releases up to 256 bytes in
UTF-8 chunks of at most 16 bytes. One output sequence orders status,
stdout, stderr and terminal exit. A cumulative acknowledgment releases
consumed frames. A zero-byte window pauses data delivery. A heartbeat
polls without extending authority. Exit reports code or failure reason,
timestamps, elapsed time and stream byte counts. Signal is null.

The node holds up to 256 sessions in memory and tracks up to 4,096
recent IDs for 30 seconds. Replay expires ten seconds after the command
deadline and always requires current authority. Replacing the edge keeps
replay available. Restarting the node loses it.
See the [drain procedure](../operations/edge-drain.md)
and the [Python](../../sdk/python/README.md) and
[TypeScript](../../sdk/typescript/README.md) preview examples.
