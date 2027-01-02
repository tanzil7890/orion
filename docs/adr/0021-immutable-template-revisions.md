# 0021. Bind publication to an immutable signed Flash revision

A mutable tag cannot select execution bytes. Bind a project, name, positive
sequence, pinned guest and lockfiles, exact Flash ABI and resources, empty
warm snapshot and four evidence digests in a typed JSON document. Use its
canonical SHA-256 as the revision. Require a domain-separated Ed25519
signature verified under an independently provisioned public key. Reject
unknown fields, alternate encodings, additional host rights and mismatched
scope or platform. Use the same verifier at import and on the node.

Separate the unprivileged build, disposable KVM capture, review and signing
steps. A worker sees neither signing credentials nor customer inputs. The
development issuer authorizes a single run only. In the isolated test a
root-owned independent reference also binds the precise bytes allowed into
the snapshot loader. Never pass a caller-selected snapshot to a VM.

Use separate CAS media kinds for unencrypted components and tenant-empty
templates. A tenant checkpoint still requires the encrypted descriptor,
key and signed lease checks of [ADR 0016](0016-one-use-encrypted-checkpoints.md).
The mutable catalog contains lifecycle state and pins outside the signed
bytes. Retire revisions by withdrawing new admission before releasing old
pins. Keep the append-only schema and immutable history on rollback.

This decision covers private development. It does not confer production
trust, support arbitrary OCI activation, authorize a different host
configuration or replace identity, revocation and operator review at G5.
