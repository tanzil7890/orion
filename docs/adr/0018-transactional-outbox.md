# 0018 · Commit request keys, operations and delivery together

Accepted for Milestone 6 package 25 in the PostgreSQL adapter. Extends
[ADR 0017](0017-postgres-metadata-authority.md). [ADR 0007](0007-idempotent-operations.md)
continues to govern the in-memory development API. Its retry history
still ends at process exit.

## Decision

After authentication, authorization and admission, use `Repository::submit`
within the caller's scoped transaction. Bind the organization, project,
full 64-bit actor, mutation kind (method and normalized route), optional
typed target and a versioned digest of the caller's key. PostgreSQL 16
treats two absent targets as equal in this unique constraint. Compare the
[shared v1 request hash](../../crates/orion-application/src/idempotency.rs)
over validated inputs, including the expected version. The first accepted
create pins the trusted resolver's digest. A later clock or resolver
change cannot turn an identical retry into a different request.

Reserve an operation ID with a deferred, scoped foreign key. A concurrent
loser reads the committed winner in a new statement at read committed
isolation. Changed input returns `idempotency_key_reused`. Matching input
appends a replay entry and returns the **current original operation**
before checking the now possibly stale resource version. The caller must
reauthorize every retry. Return only after commit. A failed transaction
cannot reserve a key. A lost acknowledgment can leave a committed write.
Retry the same authorized request and key to discover the result.

A new operation, the lifecycle mutation, the initial journal entry, an
audit event and a reconciliation notification commit together. Lock the
sandbox before the operation. Allocate sequence numbers under that lock.
Journal each accepted transition, including implicit cancellation, and
publish an audit reference for that version. A retry records history only.
Database time records when a row was written. Ordering comes from the
operation-local sequence, so multiple events can share a timestamp and
a generation.

## Delivery and limits

One `dispatch_once` call attempts at most one scoped event. Claim an
available row with `SKIP LOCKED`, a random token and a 30-second deadline
on the database clock. Release locks before invoking the consumer.
Revalidate the event and token and recheck expiry at the write. The
append-only inbox row is the local effect. It indexes an audit version
or stores a reconciliation notification. Its scoped event ID and its
topic, operation and version are independently unique. A composite
foreign key pins the exact source. Each audit version stands alone,
so reordering and gaps for retries cannot replace a newer observation.

A superseded, running, terminal or stale-fence operation produces only
a suppressed receipt for reconciliation. A notification never confers
execution authority. A future reconciler must recheck current ownership
and state. Acknowledge only a committed receipt under the live token.
If a worker exits after consumption, reclaim the same event after expiry
and acknowledge its duplicate without repeating the effect. Polling
workers must keep invoking the dispatcher for progress. There is no
background service, broker or external exactly-once guarantee here.

The adapter retains keys, journal and delivery rows. Deletion, compaction,
capacity policy and deployment failover require qualification before
production. History reads return at most 256 entries per page. No guest
contents, raw retry keys, credentials or VM commands enter the event
payload. This change introduces no external dependency.

## Migration and rollback

Apply [migration 3](../../migrations/control/0003_events.sql) as the owner.
Install the [restricted grants](../../tests/integration/postgres/main.rs)
before creating a pool. Earlier operations have no inferred key or
delivery. Their first transition records the prior state as `imported`
without scheduling it. Preserve the expanded tables and ledger on
rollback. Stop new dispatch and use a compatible writer that respects
committed keys and event history. A binary accepting only version 2
refuses this schema. Do not start mixed writers or erase retry evidence.
See the [verification guide](../architecture/control-plane.md).
