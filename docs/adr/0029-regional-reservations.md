# 0029 · Reserve node capacity and transfer control authority atomically

Accepted for Milestone 6 package 26. This extends
[the PostgreSQL authority](0017-postgres-metadata-authority.md) and
[durable request handling](0018-transactional-outbox.md).
A delivery receipt can wake a scheduler. It conveys no ownership.

## Context

Counting reservations through a project's row policy hides other projects
on the same node. Two schedulers could each see a free slot. A count made
before a transaction can also be obsolete by the time the winner writes.
The capacity authority must cover the whole node without revealing a
different tenant's lease.

## Decision

Use an owner-provisioned inventory with one row per physical node ID.
The operator must verify that identity, the isolation baseline, runtime,
capability grants, artifact digest and allocatable resources after host
reserves. Reattestation lasts 60 seconds. Only health, drain state and
scoring hints may change on refresh. A missing report stops new placement.
The development adapter trusts the inventory writer. Authenticated remote
registration and independent health checks belong to package 27.

Keep selection [pure](../../crates/orion-placement/src/filter.rs). Consider
up to 256 current inventory entries in the requested region. Reject a
larger set instead of silently truncating it. Require a matching Linux
x86-64 KVM Flash revision, ABI, CPU domain, security and isolation classes,
network policy and full capability set. The qualified slot uses 1,000 CPU
millicores and 384 MiB. Charge the entire admitted storage and artifact
size plus one slot. The caller supplies trusted residency, policy and
artifact requirements. An existing cache entry earns a scoring bonus only.
Unsupported backends, named volumes and cross-host restore stay disabled.

Rank eligible entries by locality, expected readiness, headroom, pressure,
errors and throttling. Prefer placement outside the project's occupied
failure domains and nodes. Break ties by ascending stable node ID. A
returned decision includes the factors and charge. The project preference
is advisory. It provides no global queue fairness or quota guarantee.

Use a dedicated scheduler role. Only global capacity counters are writable
on inventory rows. Lease records use forced organization and project row
security and scoped foreign keys. Ordinary sessions cannot change the
assignment or fencing token. The trusted services control transaction-local
scope. Never expose arbitrary SQL to tenants.

## Transaction and recovery

1. Lock the scoped sandbox, then its pending create operation. Verify its
   generation and fence. Acquire capacity with a guarded update that
   checks current counters, inventory and eligibility again. A concurrent
   loser may try another eligible node before any external effect.
2. In the same transaction update the sandbox and operation to the next
   fence, advance the resource version, preserve the desired generation
   and record one unreleased lease. A unique index prohibits a second
   current writer. A rollback reverses every change.
3. Compare the complete grant on renewal, dispatch, observation, completion
   and release. Renew for up to 30 seconds from database time, bounded by
   inventory freshness. Preserve the original deadline across renewal.
   Check the earliest deadline against the database clock again just
   before commit. No external call belongs inside the transaction.
4. An unused grant can be returned. Confirmed activation failure or pending
   cancellation retires the grant in the same transaction. Unknown outcomes
   retain capacity. Reclaim after expiry plus five seconds. Expired running
   work becomes uncertain and cannot be dispatched again. A pending create
   can acquire a new lease with a higher fence. Retired generations still
   reject callbacks without credentials.

These intervals are local adapter parameters. The final database check
does not bound the time to receive a commit acknowledgment. Never use
the returned timestamp as a runner clock or send an execution command
based solely on this record. Before integrating real nodes, verify signed
admission and local monotonic stop deadlines with explicit bounds on
round-trip time and clock uncertainty. Test partitions and independent
fencing at each resource authority. Existing HTTP and runner paths remain
separate. There is no production lease or failover claim.

## Upgrade and rollback

Apply [migration 4](../../migrations/control/0004_placement_leases.sql)
with a separate owner. Narrow prior blanket sandbox insert grants to
the [explicit input columns](../../tests/integration/postgres/main.rs).
Stop incompatible writers before changing grants. Prior records acquire
no implied lease. Refuse inconsistent assignments and excessive privileges.
On rollback stop placement and drain or safely expire existing leases.
Preserve the expanded schema, counters and history. Use a compatible
writer that checks managed generations. The earlier binary's schema
guard refuses the new version.
