# 0031 · Persist modeled HTTP lifecycle operations in PostgreSQL

Development decision for Milestone 6. Extends [transactional admission](0018-transactional-outbox.md).
A service restart must preserve accepted operations, caller retries and
page boundaries. A model must never advance a live worker or checkpoint.

## Authority

Select `dev-postgres` and explicitly configure `postgres-model` on the
loopback server. Keep the existing bearer token, fixed development actor,
stable organization and project, payload limits, admission, ETags and
idempotency scope. Use a private Unix socket, peer authentication and a
restricted, non-owner application login. Never give this process the
scheduler role. Release builds exclude this adapter.

One bounded worker owns a synchronous connection. It can accept up to 64
queued requests. The worker returns a mutation only after commit. A lost
commit response is ambiguous. Retry with the original key. Replace a lost
connection between requests, preserving the configured authority. Liveness
is independent of the connection. Readiness requires a working transaction.

Creation validates the existing development registration and assigns a
versioned model digest. Require that digest, the development template,
automatic profile, original fence and no assignment on reads, changes,
recovery and delivery. Enforce the existing admission limits per project
under a transaction-scoped advisory lock. A replay remains readable at
capacity. The model shares the lifecycle and operation state machines.
Each turn commits at most one phase, with dispatch and completion journaled
in their respective transactions. Rediscover outstanding work after restart.
No external guest effect is inferred from modeled hibernate or resume.

## Listing

[Migration 6](../../migrations/control/0006_sandbox_pages.sql) adds an
immutable insertion position and original top-level transaction ID.
Capture the first statement's visibility snapshot and upper position.
A continuation sees current status for the original membership, including
tombstones. A transaction that had a lower sequence number but committed
later cannot appear. A token is a random reference, scoped to organization,
project, actor, page size and optional model digest. It can be reused for
five minutes measured from the first page. Keep at most 1,024 cursor slots
per project with snapshots bounded to 16 KiB. Recycle expired slots only.
A contended slot can return resource exhaustion. No open transaction or
guest data is retained between requests.

Use a migration window for the table rewrite. Prior rows receive an initial
sequence order during migration. Application grants exclude the insertion
metadata. Grant only the [cursor columns](../../tests/integration/postgres/fixture.rs)
and verify effective privileges. Rollback keeps the expanded schema.
See the [failure procedure](../operations/database-failover.md).

## Evidence

`just test-postgres` runs the existing loopback contract against the real
binary, [process interruptions](../../tests/contract/postgres_http_test.py)
at each modeled transition, loss of the database login, and
[concurrent pagination](../../tests/integration/postgres/pages.rs).
These checks do not qualify live VM hibernation through the database,
database promotion, or production HTTP serving.
