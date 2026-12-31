# 0027 · Register nodes and reconcile uncertain Flash activation

Accepted for the development adapter in Milestone 6 package 27. Extends
[regional reservations](0029-regional-reservations.md) and the
[control metadata contract](0017-postgres-metadata-authority.md).

## Decision

A capacity reservation identifies a potential writer. It cannot prove
that a slot started, is still running, or has stopped. Preserve three
independent sources of evidence.

- PostgreSQL owns desired state, assignment, capacity and fencing.
- A single node agent journals signed intent before invoking the runner.
- The runner independently enforces a local stop deadline. Only inspection
  of the exact slot can confirm that it remains live or has quiesced.

Use the existing ring Ed25519 implementation and separate operator-pinned
keys for the controller and each node. Sign a versioned message type and
its payload. Verify the signature before decoding. Bound each envelope to
8 KiB. Use private, authenticated, deadline-bounded channels. The signed
envelope provides no confidentiality. The adapter opens no public listener.

## Registration

The inventory owner enrolls one unique key and an approved descriptor.
Enrollment grants no placements. A five-second one-use database challenge
binds each signed report to that identity. The first report and subsequent
heartbeats recheck local health. Require exact agreement on identity,
region, profile, template digest, runtime, security baseline, capabilities
and capacity. A node may withdraw health, drain or change scoring hints.
It cannot clear an operator cordon. Manual inventory remains separate.
A heartbeat never extends an existing grant.

A report expires 15 seconds after challenge issue. Missing evidence makes
a previously reporting node suspect and blocks new work. Independent
operator confirmation after timeout makes it lost. This is terminal for
the enrolled identity. Keep leases charged during the safety interval.
Do not infer loss, revoke a live writer or hand off a volume from a missed
heartbeat alone. Inventory provisioning and self-tests remain trusted
operator inputs. No remote attestation or fleet discovery is implied.

## Activation and recovery

1. Scan up to 64 scoped create operations at a time. Re-read the sandbox
   and operation under lock. Reserve eligible capacity using the same
   atomic fence transfer as package 26.
2. Request a signed offer from the selected node. Check the fresh control
   challenge, scope and complete grant. The node binds a fresh nonce to
   this offer and starts its local timer. One exchange is active per agent.
3. Commit dispatch, observed progress and the SHA-256 digest of the exact
   command with an independent ticket in one transaction. Verify the
   original grant and inventory deadlines again before commit. Send the
   signed command only after successful commit. Never hold row locks
   across node I/O.
4. The node checks the command, probe freshness, local capacity and prior
   ownership. It syncs the signed intent to a private locked directory
   before starting or renewing. A fresh process cannot accept an old
   challenge. A higher fence cannot replace an unconfirmed live writer.
   Journal entries retain prior authority and signed evidence. Corrupt
   records block opening. The journal refuses entry 1,025, preserving
   earlier tombstones until an operator can drain and retire the identity.
5. Verify the exact signed receipt against the live assignment and the
   pending digest within three seconds. A successful receipt commits
   readiness and operation success together. Confirmed absence fails an
   unfinished create and releases capacity. Preserve historical success
   if a later observation fails the sandbox.
6. On interruption or an expired ticket, inspect. Never send a second
   start for that grant. An unknown result retains capacity. A missed
   renewal requires inspection, then immediate renewal on confirmed
   liveness. A successful inspection cannot prove the extension arrived. Reap only after
   database expiry plus five seconds. The existing expiry path records
   unresolved effects and prevents automatic replay.

Use database time for metadata. Start the local timer **before** sending
the offer. Charge all transit, locking and commit time against the signed
budget of at most 15 seconds. Reject round trips over two seconds. Subtract
another second for clock uncertainty and require over four seconds of
remaining authority to report ready. Linux uses the boot clock. Local
deadlines cannot be copied to another boot or extended by a heartbeat.
These are development bounds. A deployment must qualify clock drift,
suspend, stop latency and the independent resource authorities.

## Rollout and rollback

Apply [migration 5](../../migrations/control/0005_node_authority.sql) with
a separate owner. It preserves existing manual nodes and leases. Extend
only the scheduler's update grant to the pending digest, deadline and
renewal flag.
Previous binaries refuse the expanded schema. Stop dispatch, cordon the
node, confirm quiescence or observe safe expiry, reap, and retain the
expanded schema, ledger and journal for recovery. Never erase a journal
to clear a duplicate or ambiguous activation.

Run [the recovery tests](../../tests/chaos/control-restart/reconcile.rs)
with `just test-postgres`. A child process holds a slot until its independent
deadline. It runs no guest code. The Linux Flash worker binds a fixed
expiry to broker proofs. Live renewal needs separate runner and broker
qualification. The default HTTP service, production builds, volume writes,
checkpoint admission and guest execution stay outside this adapter.
