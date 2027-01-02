# Replace a private Flash edge

Use this procedure only in the [disposable Linux qualification](../../tests/conformance/runtime/flash/recovery.py).
The [routing guide](../architecture/data-plane-routing.md) lists the service
identities and sockets. Keep signed records, route tokens, reconnect
credentials, stdin and guest output out of logs, command lines and files
shared with other accounts.

## Drain and reconnect on the same host

1. Confirm a healthy worker and enough time on the current grant. As the
   controller, request `stats` over the edge admin channel. Record edge
   and node authentication, directory, dispatch and total latency buckets
   plus edge misses, connections and reuses. These aggregate counters
   reset on restart. They do not establish that a particular call ended.
2. Consume the current batch and save the private client cursor. It
   includes the execution ID, resume secret, next input sequence and
   last consumed output sequence. Keep one producer per session.
3. The [controller fixture](../../tests/conformance/runtime/flash/recovery_control.rs)
   sends `{"type":"drain","grace_ms":3000}`. Wait for acknowledgment.
   The edge immediately refuses new starts with `unavailable`. Existing
   streams may continue within the grace period and their original
   deadlines. Grace can be 0–10,000 ms. Further drains can only shorten it.
4. Stop only the edge unit. Leave the node, broker and VM running.
   The supervisor can now remove the edge's stale client and admin sockets
   and start the replacement with the same trusted node and public key.
   Verify socket ownership, permissions and peer identity. An empty edge
   can fetch an unexpired signed record from the node.
5. Use `client.session(cursor).resume()` with current authority for the
   same principal and binding. Check contiguous sequence numbers, final
   exit and byte totals. The [live exercise](../../tests/integration/edge-node/preview_live.py)
   consumes half the identity before drain, resumes the remaining half
   on the replacement and checks the full identity and retained counter.

## Recover terminal output

Ordinary edge replacement preserves the node's stream table. To exercise
[`dev-replay`](../adr/0034-terminal-stream-recovery.md), the fixture also
asks the node to `reload` over its local management socket while the
worker remains live. Finish or cancel pending input first. A busy registry
returns `conflict`. A reload never extends the grant or replay window.

On a journal or clock failure, stop admission. Preserve
`/var/lib/orion-replay` and its separate key at
`/run/orion-flash-config/replay.key`. Check storage integrity, same-boot
clock continuity, key ownership and the exact live assignment. Never
recreate the initialization marker, discard a suspect journal or use
saved output to establish worker readiness.

## Reconnect through the private TLS edge

The [two-kernel exercise](../../tests/integration/edge-node/private_hosts.py)
starts a second edge before issuing the grant. The client starts over
Unix, consumes half the identity and resumes through
[`PrivateClient`](../../sdk/python/README.md) after registry reload.
The new edge fetches its record from the node. With PostgreSQL stopped,
expect three exec frames at the node and only two guest calls. Resume
replays the saved output. Identity and counter reads invoke the guest.

Drain commands require access to the edge's local admin socket. The
fixture stops the second edge after the client finishes. The TLS listener
accepts execution frames only. For a failed handshake, verify the private
link, clocks, server name, ALPN, trust root and exact peer pins on each
hop. Never switch to plaintext. To rotate a test pair, drain and replace
both endpoints with matching identities. When retiring the test network,
stop issuance, withdraw credentials and close the listeners first.

## Revocation and failures

Stop issuing for the old revision first. Send its signed revocation to
the node and wait for acknowledgment, then push it to each reachable edge
through its local admin channel. Check each reply. A revoked binding
returns `forbidden`. Never replay an earlier positive update to restore
access. A disconnected process may still admit work until the existing
signed window closes, at most ten seconds
from issue under the host clock assumptions. Neither drain nor revocation
undoes work already dispatched.

| Observation | Response |
| --- | --- |
| `unavailable` or `resource_exhausted` | Respect the 100 ms or 1,000 ms retry hint respectively. Recheck authority before reconnecting. |
| Lost response, deadline or `outcome_unknown` | Resume the same execution. Never repeat a start to infer the outcome. |
| Resume reports `not_found` or `precondition_failed` | The node lacks the session or required history. Reconcile the effect independently. |
| `stale_fence`, `forbidden` or invalid credentials | Stop using the grant. Verify assignment, policy, trusted key and clock with the controller. |
| Controller or PostgreSQL unavailable | Use existing valid authority only. Stop on expiry and follow [database recovery](database-failover.md). |

Cancel or close can end a pending input stream. Interrupting a running
managed call can retire its worker session. Inspect the exact assignment
before continuing. Use drain for routine replacement.

Run `just test-edge` for portable replay, socket and loopback TLS checks
and `just test-postgres` for issuance checks. `just benchmark-edge`
measures offline verification and hot gateway dispatch to a no-op backend.
The [isolated Linux workflow](../../.github/workflows/orion-isolation.yml)
runs the KVM, database outage and replacement exercise. Compare the
`pushed` and `replacement` snapshots in `ORION_EDGE_METRICS`. Expect
zero misses before drain, one lookup on the replacement and connection
reuse in both. Histogram counts use inclusive microsecond upper bounds.
