# 0016 — Publish and consume encrypted Flash checkpoints once

Development decision for package 23. This supersedes the storage format in
[0012](0012-secret-exposure-and-checkpoint-eligibility.md) for new writes.
Its exposure and revocation rules still apply. It connects the contracts
from [0014](0014-versioned-signed-snapshots.md) and
[0015](0015-content-addressed-local-cache.md) to the Linux broker.

## Scope and authority

The old envelope protected only the VM image. The broker now captures
both the serialized image and a canonical copy of the private workspace.
The same authenticated Flash v2 route owns the operation. A session holds
the exclusive lineage and mount locks. Network, secret, tool and filesystem
calls run synchronously on that session. The broker checks the grant and
exposure marker, syncs the workspace and grants one capture. The worker
serializes the idle VM through the pinned SDK. A consumed or expired safe
point cannot issue another checkpoint.

The broker signs the manifest and a separate ready receipt. It authenticates
the capture against independently checked scope, sandbox, fence, approved
policy, revocation status, image and lock identity, boot ID and CPU flags.
The active session has generation G. The control plane gives hibernation
G+1 and resume G+2 with the same fence. The receipt and encryption context
bind this transition. No client supplies a key, file path or replacement
generation. No key is shared with the worker.

## Keys and publication

The opt-in development provider derives separate signing and wrapping keys
from the provisioned vault root with HKDF-SHA256. Each checkpoint gets
a fresh AES-256 data key. The provider interface permits an independent
key service to enforce unwrap policy. No external KMS is provisioned here.
See the [format](../architecture/snapshot-format-v1.md) for the authenticated
data and [operations guide](../operations/snapshot-corruption.md) for recovery.

Prepare three verified objects under a private pending directory. Write and
sync the receipt last. Recheck live authority and atomically rename the
directory without replacement. Sync the lineage before acknowledging.
Publication failure before rename cannot expose a ready checkpoint.

Before returning image bytes the broker validates the receipt, signed
manifest, object digests, key envelope, tags and exact live workspace.
It rechecks authority, unlinks the receipt, syncs the directory and removes
the private objects. Any uncertain consumption fails closed. The worker
still validates the packed image before mapping and refreshes both guest
identity values. A crash after consumption may lose the checkpoint.
There is no replay by rerunning a workload.

## Compatibility and rollback

A lone legacy state file remains readable once under its original binding.
Mixed formats are refused. Never fall back from a failed v1 verification.
Drain active leases and consume or explicitly delete v1 checkpoints before
rolling back the broker. Older binaries cannot consume the new format.
The original control process, host boot, private workspace and vault root
must survive. This design provides no distributed fencing, persistent
control plane, cross-host restore, external rollback protection or protection
against a compromised broker. Mac Flash snapshots stay process-local.
