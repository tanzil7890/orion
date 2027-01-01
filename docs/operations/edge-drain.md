# Replace a private Flash edge

Use this procedure only in the [disposable Linux qualification](../../tests/conformance/runtime/flash/recovery.py).
The [routing guide](../architecture/data-plane-routing.md) lists the service
identities and sockets. Keep signed records, route tokens, reconnect
credentials, stdin and guest output out of logs, command lines and files
shared with other accounts.

## Drain and reconnect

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
4. Stop only the edge unit. Once stopped, the supervisor can remove its
   stale client and admin sockets and start the replacement with the same
   trusted node and public key. Leave the node, broker and VM running.
   Verify socket ownership, permissions and peer identity. An empty edge
   can fetch an unexpired signed record from the node.
5. Use `client.session(cursor).resume()` with current authority for the
   same principal and binding. Check contiguous sequence numbers, final
   exit and byte totals. The [live exercise](../../tests/integration/edge-node/preview_live.py)
   consumes half the identity before drain, resumes the remaining half
   on the replacement and checks the full identity and retained counter.

## Revocation and failures

Stop issuing for the old revision first. Send its signed revocation to
the node and wait for acknowledgment, then push it to the edge and check
the reply. A revoked binding returns `forbidden`. Never reinstate it by
replaying an earlier positive update. A disconnected process may still
admit work until the existing signed window closes, at most ten seconds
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

Run `just test-edge` for portable checks and `just test-postgres` for
issuance checks. `just benchmark-edge` measures offline verification and
hot gateway dispatch to a no-op backend. The
[isolated Linux workflow](../../.github/workflows/orion-isolation.yml)
owns the KVM, database outage and replacement exercise. Compare the
`pushed` and `replacement` snapshots in `ORION_EDGE_METRICS`. Expect
zero misses before drain, one lookup on the replacement and connection
reuse in both. Histogram counts use inclusive microsecond upper bounds.
