# Local snapshot corruption and recovery

## Broker-owned checkpoints

The broker stores each hibernated lineage under its private directory in
`/var/lib/orion-broker`. Only `checkpoint/ready` with three authenticated
origin objects is eligible for v1 recovery. A crash before rename can leave
`checkpoint.pending`, which the exclusive owner can reclaim on the next
authorized publication. Never promote it manually, manufacture a missing
receipt, edit `files`, or remove a taint or revocation marker.

Use the [authenticated lifecycle](../security/capability-model.md#hibernate-resume-and-delete).
On failure inspect the operation before retrying. A missing consumed receipt
means there may have been a delivery. Do not replay it. Preserve evidence
under the operator's retention policy, then explicitly delete the failed
lineage through the API. Never purge broker objects through the standalone
cache tools. A legacy `state` file is valid only without v1 directories.
See [ADR 0016](../adr/0016-one-use-encrypted-checkpoints.md) for rollback.

The remaining sections concern operator-owned standalone stores and caches.

## Set storage limits

Provide an operator-owned directory with mode `0700` under trusted parents
on a local filesystem. Use a dedicated account, with no other writers.
All processes must use the same limits for a partition. Choose 1–4,096
objects, a positive committed-byte limit and a free-space reserve. Verify
adequate capacity for the complete snapshot including its manifest.
The store checks available space before transfer and after file sync.
The reserve is a best-effort watermark on a volume shared with other writers.

`Cas::usage` reports admitted bytes and counts, quarantined bytes and counts,
and staging reservations. Quarantine consumes committed capacity. Staging
has a separate budget equal to the committed limit and reserves full
declared lengths. Plan for both plus filesystem overhead. Origin and cache
are separate partitions. Never use an evictable cache as the only copy.

## Handle failures

1. Stop attempts to use the affected snapshot. Record the partition,
   expected digest, error code and counts privately. Never log blob contents,
   key material or the full manifest. A failed permission, owner or file-type
   check requires investigation of the storage root. Do not follow a link
   or normalize permissions on an unknown file.
2. Drain readers. Open the relevant partition or call `Cas::scrub`. Scrubbing
   hashes published objects, renames damaged entries into quarantine when
   unpinned and removes abandoned staging files. A live lock protects an
   active transfer or reader. Retry the scrub after pins drain. A wrong
   caller length alone leaves an intact object in place.
3. On a sync failure with an unknown publication outcome, reopen and
   verify the expected digest before deciding whether to retry. Inspect
   the [signed reference](../architecture/snapshot-format-v1.md) with an
   independent expectation. A bad signature, capture, profile or nonce
   requires investigation even if the object digest is correct.
4. For a damaged replica, verify a trusted origin copy before a bounded
   refill with `cache_verified`. On an origin failure preserve evidence
   and recover from a separately authenticated copy. If none exists,
   report the snapshot unavailable. Never substitute a fresh guest.
5. After incident review and approved evidence retention, an operator may
   call `purge_quarantine`. It deletes **all** quarantined files in that
   partition. Normal eviction skips quarantine. `collect` requires the full
   retained set of manifest and descendant digests. Apply it to origin
   data only with authoritative retention information.

Run `just test-snapshot` to reproduce truncation, same-size corruption,
unsafe links, interrupted writes, quota pressure and pin races in temporary
directories. No automated service repair or cloud recovery is enabled.
