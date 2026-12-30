# 0015 — Separate local object retention from cache eviction

The [package 23 broker](0016-one-use-encrypted-checkpoints.md) uses the private origin with a separate publication transaction. Disposable cache eviction remains independent.

Accepted for owner-controlled local filesystems on Linux and macOS.

An interrupted transfer must leave no partially published object. Evicting
a blob by name can race another process between lookup and use. A shared
digest across tenants also risks leaking whether an object exists.

Use one private partition per organization and project. Separate local
origin storage from disposable replicas. The origin rejects a new object
when full. The cache can remove unpinned objects in order of last access.
A mark set protects only the current explicit collection. Retention across
cache pressure requires a live pin or a separate retained origin copy.

Keep the directory as the index. Serialize metadata changes with an
independently opened directory lock. Stream into a private random file
outside that lock. A successful upload syncs the verified file, uses
exclusive rename and syncs the directory. Every returned reader holds a
shared lock on the same file it verified. Collection requires an exclusive
lock. A crashed process releases both transfer reservations and pins
through the kernel. Scrubbing reclaims abandoned staging files and
isolates corrupt objects. See [the recovery procedure](../operations/snapshot-corruption.md).

This trades directory scans and read-time hashing for a small, recoverable
index with no journal or database. Bound object counts, bytes and concurrent
staging. Use a trusted dedicated account and local filesystem with reliable
advisory locking and sync. A hostile writer under that account or a shared
network filesystem is outside this decision. Neither origin nor cache
provides a transaction over a whole snapshot.

Rollback stops writers, releases pins and discards disposable replicas
after checking the origin. Preserve any unique origin objects. No runner
or broker recovery code depends on the cache.
