# 0011 · Admit signed project capabilities through a separate service

This decision extends [0010](0010-flash-qualification.md). It applies to the
opt-in single-project development profile. The control process authenticates
the operator. A distinct unprivileged service owns files, TLS connections,
the tool registry, synthetic credentials and checkpoint encryption. The
isolated worker still has only Unix sockets and a private network namespace.
It connects through a read-only bind mount. The guest sees no host socket,
key, path or network device.

## Authority

The project policy is explicit. Required capabilities in a create request
are placement constraints. A deployment supplies the maximum grants for its
single authenticated project. Omission denies a grant. The policy compiler
validates typed JSON, sorts grants and addresses, hashes canonical fields
and signs the versioned bundle with Ed25519. An independent revision pin
rejects stale bundles. The trusted provisioner installs the public key
separately. A compromised provisioner or control signer is outside this
development threat model.

The issuer signs the build identity, policy digest, tenant, sandbox,
generation, fence, lease expiry, deadline, sequence, request ID and exact
action. The broker checks the peer UID and GID, verifies every signature
and enforces ordering on a single active stream. A stream cannot switch
leases. The worker cannot select a second broker or downgrade an authorized
stream. The node passes bounded strings without parsing tool arguments,
file operations, credentials or URLs. Responses carry stable error codes.

## Tradeoffs

We reuse Wasmi inside the VM, the pinned VM SDK for lifecycle and OCI state,
rustix for descriptor-relative filesystem access, libcurl for HTTPS, ring
for Ed25519, HMAC and authenticated encryption, and tempfile for publication.
Both guest and host builds use reviewed lock templates. The interpreter
increases the guest image size. The new upper bound is 1.5 MiB, and an
exact SHA-256 check still gates the build. The mutable workspace is a
private directory with a fixed quota. The pristine template remains
immutable. A broker failure can retire a lease. A node or control restart
requires recovery work in later milestones.

The hosted qualification keeps the original model and fixed-function
contract alongside a separate brokered service configuration. Revert by
discarding the disposable VM or starting the model with the selector unset.
The release control binary has no development runtime.
