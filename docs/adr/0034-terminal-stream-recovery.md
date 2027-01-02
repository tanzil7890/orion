# 0034. Recover completed exec output under the original grant

[ADR 0019](0019-short-lived-route-tokens.md) makes the edge replaceable.
A node stream registry can also lose memory after execution but before the
last frame reaches the caller. Reissuing the command can duplicate its
effect. Keep bounded terminal results and delivery state in a dedicated
journal, without persisting authority to run a worker.

## Decision

Opt into `dev-replay` for a trusted single-writer Unix directory. Acquire
an exclusive lock. Initialize once in a new mode-0700 directory. Use a
dedicated 32-byte key outside that directory. Authenticate the device and
inode, format and contents with Orion's existing AES-256-GCM envelope.
Keep one 0600 current image and at most one staging image, each at most
2 MiB. Reject symlinks, extra links, foreign owners and changed live images.

Commit an intent before dispatch, then publish terminal output and cursor
changes before releasing a response. Sync the staged file, atomically
rename and sync the directory. Recovery requires the original key and
a valid committed image. An interrupted operation can report
`outcome_unknown`. Never reconstruct pending stdin, reissue a start or
infer that a worker is alive. The full bounded image is written per
transition. This profile trades write cost for a simple recovery boundary.

Preserve the 256 sessions, ten seconds past the command deadline, 4,096
recent IDs and thirty-second tombstone retention. Admit a new durable
UUIDv7 start only within the preceding ten seconds, with at most one
second of future clock skew. Validate elapsed time across recovery.
The node rechecks the signed directory, caller, assignment, live worker
lease and policy on every replay. Require the same private cursor. A valid
renewal for the same binding may continue a session. A changed principal
or binding cannot inherit output.

## Consequences

Only a quiescent stream registry can reload in place. Outstanding dispatch
and cancellation callbacks block reload even if their session has already
expired or reached a terminal state. The Linux qualification
keeps the isolated worker alive. A separate process-loss test verifies
persistence. Loss of the worker or its trusted assignment still blocks
delivery. Assume same-boot clock continuity and trusted local storage.
A privileged rollback of the entire disk after process loss, key recovery,
replication and cross-node worker takeover remain outside the contract.

On storage uncertainty stop admitting work, retain the journal and key,
and reconcile the worker before considering a fresh assignment. Never
delete a suspect journal to restore availability. To disable the feature
drain outstanding streams and return to the default memory-only profile.
Release compilation with `dev-replay` fails.
