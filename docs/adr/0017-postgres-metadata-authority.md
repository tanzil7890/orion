# 0017 · Introduce transactional control metadata on PostgreSQL

Accepted for Milestone 6 package 24. This implements the repository boundary
from [ADR 0002](0002-control-data-plane-separation.md). The in-memory
writer continues to serve the development API. Switching authorities
requires durable request keys, event delivery and restart reconciliation.

## Decision

Use a separate schema owner for migration and provisioning. The service
holds a bounded set of restricted sessions. Only the transaction entry
point accepts a scope. Its caller must authenticate the actor, authorize
the organization and project, admit the spec and resolve the template
digest before entry. Every resource lookup and update binds both IDs.
Composite foreign keys and forced row security protect against mismatched
references and omitted filters. Transaction-local settings are controlled
by trusted service code. A party with arbitrary SQL access could set them
and is outside this trust boundary.

One transaction records the sandbox and its pollable operation. Reuse
the domain constructors, lifecycle reducer and operation transitions.
Serialize concurrent intent changes on the sandbox row before locking the
operation. Compare resource version as well as generation and fence. A
superseding delete cancels pending work in the same transaction. Resolve
running or uncertain effects before advancing the generation. A lost
commit acknowledgment may mean success. Report `outcome_unknown` and
inspect before retrying. Never issue runtime calls while holding rows.

## Dependencies and consequences

The synchronous Rust driver `postgres` 0.19.15 is the maintained
rust-postgres client for blocking workers, licensed MIT or Apache-2.0.
It supports parameter binding, JSONB and UUIDs without a new native client
library. Its registry checksum is
`e1a55372887678206509240ec3c7dccea84d15752ed5a08a5c39ab7c73726def`.
[Cargo.lock](../../Cargo.lock) pins the graph. The generated
[notices](../../THIRD_PARTY_NOTICES.md) record licenses. Run `just security`
for advisory, source and license checks. Keep this dependency out of
domain, runtime, node and default control builds.

The caller supplies dedicated connections and owns transport security,
credentials and replacement of failed connections. The test launcher
supports a private local socket. There is no remote database deployment,
high-availability claim, automatic retry, or durable HTTP admission yet.

## Rollback

Keep both SQL steps append-only. The second adds nullable columns and
indexes. Earlier read and write shapes still work. Refuse a missing,
altered or unknown migration history at service startup. A prior binary
with a stricter version gate needs a separately tested compatible build.
Leave the expanded schema in place when reverting the adapter. See the
[control metadata guide](../architecture/control-plane.md).
