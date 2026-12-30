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
   See the [test grants](../../tests/integration/postgres/main.rs) and
   [startup checks](../../crates/orion-store/src/role.sql). The service
   does not own any table. Never pass a privileged client or a session
   with an open transaction to the pool.
3. Give `Pool::new` 1–32 dedicated connections on a blocking worker.
   Use `pool.transaction(scope, |repo| ...)` after authorization. The
   [repository](../../crates/orion-store/src/repository.rs) exposes
   `create`, `get`, `operation`, `request`, `observe` and `advance`.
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
Package 25 adds durable idempotency, journal and outbox semantics. Later
packages add scheduling, ownership transfer and restart reconciliation.
The PostgreSQL adapter has no access to guest contents, snapshots or secrets.
