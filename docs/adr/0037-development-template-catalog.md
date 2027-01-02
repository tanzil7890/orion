# 0037. Keep publication and retention separate from execution

## Decision

In the opt-in PostgreSQL development API, the operator supplies one
verification key independently of the request. The existing bearer
principal can administer signed template metadata in its own project
only when this key and the restricted publisher grants are configured.
Leave the catalog off for a general lifecycle client. There is no
delegated publisher role in this single-principal HTTP model.

The [contract](../../api/openapi/orion-control-v1.yaml) accepts a bounded,
canonical [signed envelope](0021-immutable-template-revisions.md) for
`images:build`. This records an already qualified build. It grants no
build execution, registry fetch, VM dispatch or key enrollment. A testing
transition rechecks the signature and policy. The issuer checks the actual
compatibility evidence before signing. Every promotion revalidates it
under the current public key. Withdrawal remains possible if the original
key has been retired.

[Migration 8](../../migrations/control/0008_template_catalog.sql) adds
project-scoped tables under forced row security. A transaction serializes
each project’s changes, including receipts, monotonic publication,
withdrawal, pin acquisition, release and collection. The last published
sequence for a name survives revocation. Publish a higher sequence for a
rollback. A repeated request returns current metadata and confers no
new admission. The publisher cannot release a pin or replace an envelope.

## Admission and recovery

For the Linux qualification, commit a fresh pin of the exact published
revision before sending work. The node independently authenticates the
envelope, payloads and evidence and keeps local cache handles open. A
retention pin protects an in-flight activation. Withdrawal prevents new
admissions and does not kill a running VM. A pin alone cannot authorize
another launch. The local harness and disposable account are trusted.
The normal sandbox lifecycle cannot select a catalog revision.

The dedicated retention login cannot publish or access sandboxes. Collect
only revoked envelopes without live pins. Keep receipts, metadata and
released holder IDs. Limits include tombstones and are 64 revisions
and 4,096 pin holders per project. Reconcile interrupted holders before
release. Never assume that age proves a process has stopped. The collector
does not delete external artifacts or cached files.

Apply the additive migration with the existing owner and check the
[role grants](../../tests/integration/postgres/fixture.rs). To disable,
stop admission, remove the catalog key, return to the regular application
login and keep a version 8 compatible binary. Preserve the schema and
history. Older binaries reject this migration ledger. A stale database
copy cannot establish publication, revocation or pin status.
