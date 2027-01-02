# Control database outage and recovery

This is a development recovery procedure for one PostgreSQL 16 authority.
Production promotion, replication lag and disaster recovery remain unqualified.

1. Stop new admission and dispatch if the authority is uncertain. Keep
   process liveness separate from readiness. The PostgreSQL model returns
   an error on database loss. Never start a second in-memory writer for
   the same project. Record affected scopes, operation IDs and times.
   Keep tokens, retry keys, SQL credentials and guest data out of logs.
2. Preserve the original database, migration ledger, outbox, broker state,
   private node journals and any surviving process handles. Treat missing
   commit acknowledgments as unknown. Do not replay a runtime effect.
3. Confirm exactly one writable authority before reconnecting. If the old
   database cannot be fenced or the replacement may lack committed grants,
   keep scheduling disabled. Confirm quiescence independently for every
   affected writer, including storage and broker authority. A stale backup
   or an empty worker directory cannot establish a safe lease deadline.
4. With the owner, verify the database identity, applied migration hashes
   and scoped grants. Use the reviewed migration runner. Never edit applied
   SQL or downgrade the ledger. Keep version 8 on rollback and use a
   compatible binary. For a [template catalog](../adr/0037-development-template-catalog.md),
   reconcile revocations, publication sequences and retained pins against
   the last confirmed authority before admitting a build. After a logical restore into a different cluster,
   discard ephemeral page tokens, regenerate inserted transaction IDs on
   import and verify ordering and sequence high-water marks before listing.
   Do not carry transaction visibility snapshots between clusters.
5. Reconnect with the restricted service role. Check readiness and a
   scoped read. Poll the original operation or retry the same request with
   the original key and version. Reconcile committed intents in bounded
   turns. Duplicate inbox delivery is safe. Inspect an uncertain activation
   through the signed peer. A missing renewal response cannot extend local
   authority. Reap only when the authoritative grant and safety margin
   have elapsed. Quarantine unresolved identities.
6. For a [managed checkpoint](../adr/0032-managed-checkpoint-handoff.md),
   preserve the broker registry, including retirement records, separately
   from the encrypted data. Resolve a lost reply only through inspection
   of the exact assignment. Loss of the agent's process handle, a partial
   storage transition or disputed disk charge requires quarantine. Reaping
   compute does not prove disk cleanup. Never manually clear a charge,
   copy a receipt to another node or roll back the writer record.
7. Check journal order, pending events, lease charges, scope isolation and
   observed generations. Reopen admission only after reconciliation.
   Escalate conflicting writers, missing evidence or compromised keys.

Rehearse connection loss, rollback and process crashes with
`just test-postgres`. The launcher operates only on a private disposable
cluster. Never run its fault injections against a shared service.
