# Direct execution on a ready Flash VM

The private development profile serves one principal, one enrolled Linux
KVM node and one managed Flash v2 slot in region `local`. Replacing the edge
leaves the VM on its original node. Production serving, public access
and worker failover remain disabled. The modeled lifecycle API and
[Apple loopback endpoint](../adr/0033-private-apple-http.md) are separate.

## Same-host channels

The [restricted service unit](../../deploy/systemd/orion-edge.service)
runs `orion-edge qualify` from a Linux debug build with `dev-edge`.
Each Unix socket uses mode 0660 in a service-owned mode-2750 directory.
Receivers check Linux peer credentials before decoding a request.

| Caller (UID) | Receiver (UID) | Unix socket | Purpose |
| --- | --- | --- | --- |
| Controller (60974) | Node (60970) | `/run/orion-managed/node.sock` | Activation, signed directory updates and inspection |
| Controller (60974) | Edge (60976) | `/run/orion-edge-admin/control.sock` | Directory pushes, drain and statistics |
| Preview client (60977) | Edge (60976) | `/run/orion-edge/exec.sock` | One execution frame and response per connection |
| Edge (60976) | Node (60970) | `/run/orion-route/node.sock` | Pooled lookup and execution |

## Optional private TLS channels

With `dev-remote`, `qualify-remote` takes a pinned node address and an
optional client listener address. Both must use private or loopback IPv4.
The [Linux fixture](../../tests/integration/edge-node/private_hosts.py)
boots a second, diskless Linux kernel under KVM for the edge. A private
tap connects it to the node's network namespace with no default route.
The Python client runs in that namespace under UID 60977. The separate
managed Flash VM still executes the component.

| Connection | Fixture destination | Server name | ALPN |
| --- | --- | --- | --- |
| Python client to edge | `10.77.0.2:9444` | `orion-edge.internal` | `orion.exec.v1` |
| Edge to node | `10.77.0.1:9443` | `orion-node.internal` | `orion.route.v1` |

The [two TLS 1.3 channels](../../services/orion-edge/src/remote/identity.rs)
use separate trust roots and keys, mutual certificate validation and exact
peer certificate pins. Each caller waits for authenticated confirmation
before sending a frame. The ingress certificate for
`uid-60977.orion.internal` maps to the single enrolled principal. The
edge accepts one exec frame per client connection. Only the forwarding
channel permits node lookups. Administration stays on local Unix sockets.
See [ADR 0035](../adr/0035-private-routing-transport.md) and
[ADR 0036](../adr/0036-private-edge-ingress.md) for trust assumptions and
release restrictions.

## Where authority comes from

1. The [controller](../../services/orion-control/src/wiring/route.rs)
   supplies the authorized principal, scope, policy digest and expected
   lease. A [scheduler transaction](../../crates/orion-store/src/leases/route.rs)
   checks the exact ready assignment, successful activation and fresh node
   health. Pending or uncertain renewals block issuance. Expiry is the
   earliest of ten seconds from issue, node health expiry and three seconds
   before database lease expiry.
2. A dedicated Ed25519 key signs an exec-only token for `uid-60977` and
   a separate directory record. The controller pushes the record to the
   node first, then the local edge, and passes the token privately to the client.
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

Both transports use a four-byte big-endian length and 1–8,192 bytes of JSON. The
[exec schema](../../api/proto/orion/v1/exec.proto) describes the events.
Each client listener has four workers. The edge pools up to four node
connections. TLS handshakes have a one-second deadline. Per-frame token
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

## Replay after interruption

The node holds up to 256 sessions and tracks up to 4,096
recent IDs for 30 seconds. Replay expires ten seconds after the command
deadline and always requires current authority. The default registry lives
in memory. With [`dev-replay`](../adr/0034-terminal-stream-recovery.md),
the node commits an encrypted intent before dispatch and saves terminal
output and acknowledgments before replying. A quiescent registry can
reload on the same boot. Pending stdin is lost and interrupted work can
return `outcome_unknown`. The journal cannot restore a worker or its lease.

See the [drain procedure](../operations/edge-drain.md)
and the [Python](../../sdk/python/README.md) and Unix-only
[TypeScript](../../sdk/typescript/README.md) preview examples.
