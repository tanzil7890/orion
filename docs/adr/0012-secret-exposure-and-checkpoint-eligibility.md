# 0012 · Keep raw credentials out of recoverable lineages

The following recovery format is historical for new writes. [ADR 0016](0016-one-use-encrypted-checkpoints.md) retains the exposure rules and describes the current format and read-only legacy path.

The development provider signs bounded messages by reference. It creates
an ephemeral key for each activation. Revocation drops the key and persists
a marker outside the writable mount. The next activation honors revocation.
Neither the signing key nor its reference grants a guest access to host
memory. The public route offers no raw-secret operation.

An internal raw delivery boundary exists to test future integrations. It
persists both SecretExposed and SnapshotBlocked in one create-only marker,
syncs the file and parent, then invokes the receiver. Partial or unreadable
markers block copies. The broker checks this barrier before clone approval,
rewind, checkpoint and restore. Revocation leaves the taint intact. Delete
destroys the lineage. Payload logging is forbidden. The broker disables
process dumps and service units cap core size at zero. A synthetic log scan
has limited coverage and cannot attest to arbitrary guest memory.

## Local recovery

Hibernate requires an idle VM. The broker checks eligibility and syncs the
mount before allowing capture. The worker serializes actual machine state
through the SDK in a private, size-limited, non-executable tmpfs. The broker
accepts a bounded image and writes a new AES-256-GCM envelope with a random
nonce. Authenticated data includes the destination lease coordinates,
policy digest and pinned image identity. Publication syncs the file and
directory before success. File contents stay in the same private workspace
on this host. The checkpoint envelope covers the VM image only.

Resume verifies the envelope, consumes it once, checks the OCI files, creates
a fresh VM and refreshes the guest identity. Loss between consumption and
successful activation is an uncertain outcome. Never retry by re-executing
customer code. The control plane and host key must survive. This development
scheme has no portable recovery, remote rollback protection, distributed
lease service, persistent control database or production key provider.
Those are separate gates. See the [operator guide](../security/capability-model.md).
