# 0032. Fence managed Flash storage independently on one Linux node

## Scope

Extend [signed activation](0027-node-recovery.md) and
[managed Flash leases](0030-managed-flash-leases.md) for one enrolled
development node with a persistent private journal, durable local storage
and the [encrypted Flash format](0016-one-use-encrypted-checkpoints.md).
The controller, node, broker and isolated workers have distinct OS
identities. Only the controller talks to PostgreSQL during scheduling.
Neither the modeled HTTP worker nor the public API can select this path.

Use the existing Flash v2 script and template grants with durable checkpoint
support, no guest network and no writable workspace. Reserve a minimum
of 128 MiB for the image, staging and artifact budget. The broker's
32 active or sleeping roots and 4,096 permanent managed identities are
independent limits. Exhaustion refuses admission. Never reclaim a name by
removing its history.

## Decision

1. The scheduler reserves a scoped lease and commits the exact command
   fingerprint before dispatch. The node authenticates the challenge,
   journals the signed command and binds the entire assignment to its worker
   session. Only a signed stored start can create a new managed lineage.
   An ephemeral lease cannot acquire storage midway through execution.
2. The broker takes an exclusive directory lock and checks its own signed
   writer record under a private registry separate from the data tree.
   It binds the tenant, project, sandbox, generation, fence and assignment
   digest. Only the broker can write these files. It verifies the signed
   policy, current owner and deadlines independently of database state.
   A pending write, replaced directory, missing record on resume, mismatched
   writer or corrupted signature fails closed.
3. The controller commits a versioned hibernate intent against the current
   writer. The agent withdraws data-plane access. The broker publishes an
   encrypted checkpoint and records the SHA-256 digest of its exact signed
   ready receipt. The node needs that evidence and exit of the original
   process via its pidfd before it can attest hibernation. The node
   journals the signed result. PostgreSQL stores only the digest, releases
   compute capacity and retains the disk charge.
4. Resume requires that successful capture, the same tenant, project,
   sandbox, node, template and resources, a distinct assignment, the next
   fence and two generation increments since the previous writer. Transfer
   the disk reservation in the same transaction as assignment. At restore,
   verify the receipt and authenticated image and advance the independent
   writer record before giving the worker the image. A consumed checkpoint
   cannot be replayed. Reseed the restored guest before accepting calls.
5. Stop requires durable broker retirement, deletion of the active data
   directory and confirmed worker exit. The separate signed retirement
   record survives deletion. Only then may the scheduler release disk and
   complete an explicit metadata deletion. To remove a healthy sleeping
   managed VM, resume it first and use this stop path.

## Recovery and limits

After an ambiguous effect, rediscover the original operation and inspect
the exact assignment with a new signed challenge. A persisted terminal
receipt can resolve a lost reply after node restart. A fresh agent without
the live process handle cannot assert readiness or exit from a PID,
socket absence or elapsed time. After lease expiry plus the safety margin
the controller can reclaim compute. If storage cleanup is uncertain, retain
the disk charge and quarantine the lineage. Interrupted publication or
consumption can cost availability. There is no automatic salvage or retry
of an unknown mutation.

The broker account, pinned keys, local filesystem and trusted host remain
part of the trust boundary. Signatures detect forgery. Rollback of the entire
trusted disk remains outside this guarantee. There is no distributed storage lock, live migration,
cross-host restore, fleet failover or production admission. Keep service
keys, the journal, registry, data and migration ledger together during
[recovery](../operations/database-failover.md). The
[disposable qualification](../../tests/conformance/runtime/flash/recovery.py)
uses separate node and controller processes and kills them at distinct
points. Never use that test against retained state.
