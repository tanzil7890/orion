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
   and SELECT, INSERT and limited column UPDATE on sandboxes and operations.
   Grant read and insert access to scoped request keys. Allow inserts into
   the journal, queue and inbox only on the listed input columns. Database
   timestamps use defaults. Only the token, deadline and delivery time
   can change on an existing outbox row.
   See the [test grants](../../tests/integration/postgres/main.rs) and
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

## Verification and recovery

The [lifecycle tests](../../tests/integration/postgres/lifecycle.rs)
exercise concurrent updates, project boundaries, stale callbacks, pending
cancellation, unknown outcomes and independent readback. The
[database tests](../../tests/integration/postgres/main.rs) check forced
row security without application filters, excessive grants, migration
compatibility, rollback and lost sessions. The disconnect test deliberately
terminates one connection in its private cluster. PostgreSQL logs that
termination during a passing run.

If startup rejects a version, verify the database, deployment revision
and ledger against the reviewed SQL. Do not edit digests, drop data or
force a downgrade. If a commit outcome is unknown, inspect the durable
record through an authorized connection. Do not redispatch uncertain work.

The API still uses its [in-memory writer](../../crates/orion-application/src/lib.rs).
The [process exit tests](../../tests/chaos/control-restart/replay.rs)
exercise database recovery after request commit and consumer commit.
Full API restart, scheduling and ownership transfer remain open.
The PostgreSQL adapter has no access to guest contents, snapshots or secrets.
