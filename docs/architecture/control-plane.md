# PostgreSQL control metadata

Run `just test-postgres` from the repository root with the
[local prerequisites](../development/local-development.md#postgresql-16).
The [test launcher](../../tools/postgres.py) creates an isolated cluster
using peer authentication and a private Unix socket. It ignores existing
PostgreSQL connection variables and `DATABASE_URL`. It starts no TCP
listener. Each Rust test uses its own database. The launcher stops the
server and removes the temporary cluster on exit.

## Repository contract

1. As the dedicated owner on an empty Orion database, call
   `orion_store::migrate(&mut owner, LATEST)`. The
   [runner](../../crates/orion-store/src/migration.rs) checks SHA-256
   digests of the ordered migration history and serializes competing
   installers with a transaction-level advisory lock. Schema and ledger
   changes commit together. Only this owner provisions a verified
   `Scope` with `provision`. Reusing a project under a different
   organization fails.
2. Use a separate service role with schema usage, ledger read permission,
   and SELECT plus limited column grants for sandbox insertion and updates.
   Operations allow SELECT, INSERT and updates to state, error and timestamp.
   Grant read and insert access to scoped request keys. Allow inserts into
   the journal, queue and inbox only on the listed input columns. Database
   timestamps use defaults. Only the token, deadline and delivery time
   can change on an existing outbox row.
   See the [test grants](../../tests/integration/postgres/fixture.rs) and
   [startup checks](../../crates/orion-store/src/role.sql). The service
   does not own any table. Never pass a privileged client or a session
   with an open transaction to the pool.
3. Give `Pool::new` 1–32 dedicated connections on a blocking worker.
   Use `pool.transaction(scope, |repo| ...)` after authorization. The
   [repository](../../crates/orion-store/src/repository.rs) exposes
   `submit`, `get`, `operation`, `history`, `observe` and `advance`.
   The unkeyed `create` and `request` methods remain available to trusted
   internal code. They journal and queue work but provide no retry identity.
   Return the transaction result to the caller only after commit. Use
   short transactions with no network calls to a runtime or broker.
4. A stale intent fails its version precondition. Late observations and
   completions fail the generation or fencing check. The same scope on
   a new connection sees committed metadata. A different scope receives
   `not_found`. The row decoder revalidates the spec, typed IDs, indexed
   state, timestamps and status. A template label is never a digest.

The [initial schema](../../migrations/control/0001_control.sql) stores
control metadata only. The [additive migration](../../migrations/control/0002_placement.sql)
reserves optional name and placement fields. API timestamps are Unix
milliseconds. SQL counters are positive signed 64-bit values. Zero in
`observed_generation` means no observation. Bounds on JSON fields, short
timeouts and fail-fast pool admission limit contention. A saturated pool
returns `resource_exhausted`. Replace a disconnected pool outside a
transaction. Locks time out after two seconds, statements after five and
idle transactions after ten. None is a lease duration.

## Retrying a mutation and dispatching events

[Migration 3](../../migrations/control/0003_events.sql) adds durable
request keys, an operation journal, the outbox and consumer inbox.
[ADR 0018](../adr/0018-transactional-outbox.md) records the trust boundary,
retention limits and rollback procedure.

After authenticating and authorizing the principal, pass the validated
mutation, its caller key, a resolved template digest for a create
(`None` for a change) and the current time. The following calls assume
a provisioned scope, an admitted spec and dedicated database connections.

```rust
let operation = pool.transaction(principal.scope, |repo| {
    repo.submit(principal, key, &mutation, Some(template_digest), now_ms)
})?;
let first_page = pool.transaction(principal.scope, |repo| {
    repo.history(operation.id, 0, 64)
})?;
let delivery = orion_eventing::dispatch_once(&pool, principal.scope)?;
```

For the next page, use the last sequence as the exclusive cursor.
A retry returns the original operation's current state. A different
body or expected version under the same key conflicts. Never invent a
new key to recover a lost response. Resolve `outcome_unknown` by inspection.

Call the dispatcher repeatedly on a blocking worker. Each call returns
`None` when no event is claimable, including when other workers hold
leases. A successful delivery reports `Applied`, `Duplicate` or
`Superseded`. A failure leaves the event recoverable after the claim
expires. The inbox holds audit references and reconciliation notifications.
A notification may already be stale when read. Revalidate ownership
before acting. This adapter has no VM command or background poller.

## Regional placement

Run `cargo test --locked -p orion-placement` for admission and scoring,
then `just test-postgres` for live concurrent reservations and expiry.
See [ADR 0029](../adr/0029-regional-reservations.md) for the trust model
and [migration 4](../../migrations/control/0004_placement_leases.sql)
for the global capacity and private lease tables.

Use separate inventory, scheduler and application sessions. Before opening
an upgraded pool, replace any table-wide sandbox INSERT grant with the
explicit column grants in [the fixture](../../tests/integration/postgres/fixture.rs).
Only the scheduler role gets `UPDATE` on the two fences and assignment
columns, and access to the counters and scoped leases. Opening either
pool with the other role is an error.

The [working examples](../../tests/integration/postgres/placement.rs)
supply admitted inputs for a pending Flash create. The following calls
use an approved node, dedicated sessions and an authorized scope.

```rust
orion_store::register_node(&mut owner, &node)?;
let scheduler = orion_store::Pool::scheduler(sessions)?;
let reserved = scheduler.transaction(scope, |r| r.reserve(operation.id, &needs))?;
let lease = reserved.lease;
let expires_ms = scheduler.transaction(scope, |r| r.renew(lease))?;
scheduler.transaction(scope, |r| r.release(lease))?; // Unused reservation only
```

Inspect `reserved.decision.factors` for the ranking breakdown.
After an ambiguous commit, recover the current grant with `assignment`
before deciding whether to act. For managed generations, `advance_leased`
and `observe_leased` check the operation, sandbox, node, lease ID, generation,
fence, quantities and expiry. Activation failure requires a confirmed
outcome. Report uncertainty when the effect cannot be established.

An operator can refresh health, drain and scoring hints on the same
verified node. Draining blocks reservation and new dispatch. Repeatedly
call `reap_one` per authorized scope until it returns `None` to reclaim
expired work after the five-second safety interval. A concurrent change
can return `stale_fence`. Reinspect the grant. A completed create remains
charged while its lease is live. Only the scheduler may withdraw an
enrolled assignment. Callers must drive the sweeper and reconciliation.
The HTTP model does not issue leases to Linux workers.

## Signed node activation

Run `just test-postgres` for the [registration tests](../../tests/integration/postgres/heartbeat.rs)
and [end-to-end activation examples](../../tests/chaos/control-restart/reconcile.rs).
The `dev-reconcile` libraries are excluded from release builds. See
[ADR 0027](../adr/0027-node-recovery.md) for assumptions and recovery limits.

### Provision and check a node

Apply migrations through [version 8](../../migrations/control/0008_template_catalog.sql).
Keep both new catalog roles out of the scheduler. The
[template catalog](../adr/0037-development-template-catalog.md) uses
separate publisher and retention grants.
Use the [restricted grants](../../tests/integration/postgres/fixture.rs).
Alongside the version 5 challenge and renewal columns, grant only the
scheduler INSERT on `stored` and UPDATE on `retained_disk` and `checkpoint`.
The application role has no lease privileges.
Keep registration separate from the scheduler. A node never receives
a database connection. Keep development keys ephemeral and distinct.

1. The trusted inventory owner calls `nodes::enroll` with the verified node
   descriptor and pinned Ed25519 public key. Manual nodes remain on the
   package 26 path. An enrolled node starts ineligible.
2. Open one [agent](../../services/orion-node/src/activation.rs) with
   the controller public key, a private mode-0700 journal directory and
   a runner that enforces deadlines independently. A fresh self-test
   must pass on every startup. Treat a corrupt journal as a quarantine.
3. Use `nodes::challenge`, `Peer::report`, `Agent::serve_once` and
   `nodes::heartbeat` to deliver and verify the signed health report on
   a private socket. Complete it within five seconds. Poll more frequently
   than the 15-second freshness window. Caller code supplies an authenticated
   stream, absolute timeout and qualified local probe. Tests use socket
   pairs and controlled probe results.
4. Check `nodes::health`. Use `nodes::cordon` to prevent new assignments.
   After clearing a cordon, wait for a healthy, non-draining report.
   A missed heartbeat blocks admission. Call `nodes::confirm_loss` only
   with independent operator evidence and after timeout. Do not reuse a
   lost node identity.

### Drive recovery

Call `Repository::activations(after, limit)` on a scoped scheduler
transaction with a limit of 1–64. Use the last operation ID as the next
cursor. Restart the scan at the beginning after a full pass. Each
[step](../../services/orion-control/src/wiring/reconcile.rs) rechecks
the grant before acting. Supply trusted placement requirements and a
private endpoint for the assigned node. Flash creates, including
compatible automatic selection, and eligible same-node resumes can
reserve capacity. The first turn issues one start or restore. Later turns inspect an unresolved effect
or renew a confirmed live assignment. The scheduler never calls the
runner while a transaction is open.

After timeout, repeat the scan. An unexpired command has up to three
seconds to return its signed receipt. A late or mismatched receipt lacks
authority. After an ambiguous renewal, a successful inspection schedules
immediate renewal because the worker may still have the earlier deadline.
A past operation success alone provides no fresh routing authority.
Call `reap_one` until empty to release expired reservations after the
safety interval. Alert on persistent uncertainty, expired grants, repeated
probe failures or journal exhaustion. Preserve the journal and investigate
the exact grant before replacing an agent. Never edit expiry timestamps
in a live installation.

Use `Reconciler::request_stop` with the exact enrolled lease and current
resource version. Continue scanning and stepping after a restart.
`delete_one_stopped` completes only explicit pending deletion after a
confirmed ephemeral stop or confirmed managed storage retirement.
A missing receipt retains
authority pending inspection or safe expiry. The [managed Linux adapter](../adr/0030-managed-flash-leases.md)
uses a separate signed broker channel and process handle.

These are caller-driven development adapters. The
[restart fixture](../../tests/chaos/control-restart/restart.rs) crashes
the controller and node together while a bounded child holds a slot.
It executes no guest code. The [isolated Linux test](../../tests/conformance/runtime/flash/recovery.py)
runs a real KVM guest under the PostgreSQL controller.

### Managed checkpoint handoff

Use an enrolled Flash v2 profile with durable checkpoint support, no
filesystem or network, and at least 127 MiB storage plus the artifact
reservation. On a successful assignment call `request_hibernate` with its
exact lease and current resource version. Continue stepping the writer's
operation ID. A separate hibernate operation becomes successful only
after the node attests both durable publication and worker exit.
The sleeping lease retains its disk charge. Call `request_resume` with
the sandbox ID and new resource version, then step the returned operation
ID with unchanged requirements. The scheduler derives the node and
checkpoint from the previous lease. On a lost response always scan for
the outstanding writer and inspect it before taking further action.
See [ADR 0032](../adr/0032-managed-checkpoint-handoff.md) for the independent
broker check, failure boundaries and deletion procedure.

## Verification and recovery

The [lifecycle tests](../../tests/integration/postgres/lifecycle.rs)
exercise concurrent updates, project boundaries, stale callbacks, pending
cancellation, unknown outcomes and independent readback. The
[database tests](../../tests/integration/postgres/fixture.rs) check forced
row security without application filters, excessive grants, migration
compatibility, rollback and lost sessions. The disconnect test deliberately
terminates one connection in its private cluster. PostgreSQL logs that
termination during a passing run.

If startup rejects a version, verify the database, deployment revision
and ledger against the reviewed SQL. Do not edit digests, drop data or
force a downgrade. If a commit outcome is unknown, inspect the durable
record through an authorized connection. Do not redispatch uncertain work.

The default development API uses the [in-memory writer](../../crates/orion-application/src/lib.rs).
[The PostgreSQL model](../adr/0031-postgres-development-http.md) adds
durable HTTP admission, scoped visibility, event delivery and bounded
recovery. Its worker never owns a VM.
The [process exit tests](../../tests/chaos/control-restart/replay.rs)
exercise database recovery after request commit and consumer commit.
The [capacity tests](../../tests/integration/postgres/reservation.rs)
verify cross-project limits, while [the security suite](../../tests/integration/postgres/placement_security.rs)
verifies role restrictions, prior-schema upgrade and row security.
See [database recovery](../operations/database-failover.md) before reconnecting.
Automatic transfer of running writers remains disabled.
The PostgreSQL adapter has no access to guest contents, snapshots or secrets.
