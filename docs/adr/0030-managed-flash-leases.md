# 0030 · Renew and withdraw a managed ephemeral Flash slot

Development decision for the Linux worker. Extends [signed activation](0027-node-recovery.md).
The existing public API, generic assignment checks, boot identity, placement
accounting and checkpoint protocol retain their separate admission rules.

## Decision

Keep the control command signed by the controller. Keep the activation
journal and readiness receipt on the node. For one exact managed slot,
require the worker and the private broker to enforce a second, independent
check on **every** call. Build the worker, node and broker together.
The private hello and route proof are version 2. Mixed versions fail closed.

- Bind the full assignment including scope, node, sandbox, operation,
  resource charge, generation, fence, grant UUID and artifact digest.
  Include that digest, the existing deadline, call ID, sequence and entire
  action in the signed proof. The broker verifies before acknowledging.
- Use the Linux boot clock for same-host deadlines. Subtract the existing
  safety margin and all transit from the controller grant. A renewal must
  move forward, satisfy the 14-second local bound, and complete before
  both the original expiry and the call deadline. Inspection is read-only.
  The isolated process keeps its own absolute expiry timer even when the
  agent is paused or a frame is incomplete. A worker cannot renew itself.
- Restrict managed sessions to the approved Flash v2 image and base
  functions. The broker opens no workspace for these calls. The existing
  HTTP Flash modes retain their fixed expiry. The managed handle exposes
  execution and rewind by exact assignment to trusted local callers.
  Execution never queries PostgreSQL.
- Pin the authenticated PID 1 of the private worker namespace with a Linux
  process descriptor before dispatch. Recheck the socket and the service
  profile. Preserve the handle across uncertain outcomes. A replacement
  process or a broken stream cannot certify the old writer's death. Poll
  the original handle. On agent process loss the descriptor is gone and
  the journal must remain conservative.

## Stop and recovery

The scheduler's versioned stop request withdraws a successful enrolled
assignment. It commits the next generation in Stopping and invalidates
any outstanding receipt before sending a command. Target the old writer
by its immutable lease. Only inspection and withdrawal are eligible.
A durable stop intent prevents future renewal even during a restart.

A confirmed stop commits Stopped and releases the charge atomically.
The original create operation stays successful. An ambiguous result
requires inspection. Database expiry plus the existing five-second
margin permits reclamation as failure without claiming a confirmed stop.
The node can continue reserving local capacity if inspection is inconclusive.
Do not erase journal entries to make a slot available. Retire a drained
identity with independent operator evidence if necessary.

Only an explicit pending delete following a confirmed stop on an enrolled
ephemeral profile may complete through this path. A tombstone cannot
stand in for broker deletion, checkpoint consumption or volume fencing.
Stop is an internal scheduler intent. No public stop route was added.

## Verification and rollback

Run `just test-postgres` for [withdrawal and late receipts](../../tests/chaos/control-restart/stop.rs).
The [isolated Linux job](../../.github/workflows/orion-isolation.yml) runs
[the signed KVM exercise](../../tests/conformance/runtime/flash/lease.rs)
after authenticated HTTP and checkpoint tests. It uses a local control
signer and temporary journal. This tests real worker behavior separately
from PostgreSQL and from fleet recovery. For rollback, cordon, stop or
safely expire all assignments, verify worker death, and replace all three
binaries together. Preserve the database, journals and outstanding intents.
