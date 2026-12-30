# 0014 — Authenticate checkpoint metadata before fetching payloads

The original decision below covers package 22. [ADR 0016](0016-one-use-encrypted-checkpoints.md) adds authenticated release to the qualified Linux broker.

Accepted for the Milestone 5 development format.

The existing Flash v2 broker checks a locally sealed image against its lease.
A digest alone cannot establish who created a portable checkpoint, which
sandbox it belongs to or whether its CPU profile is compatible. Keep the
[existing barrier](0012-secret-exposure-and-checkpoint-eligibility.md)
and the legacy recovery path intact.

Adopt [v1](../architecture/snapshot-format-v1.md) as a strictly bounded,
canonical JSON envelope. Carry its exact bytes through the internal protobuf
contract. Sign the domain-separated manifest with the workspace's pinned
Ed25519 implementation. Compare the full signed capture against
independently supplied scope, lineage, generation, fence and policy evidence.
Reject an unknown version, backend or field. A profile change requires a
new compatibility decision and golden test.

This decision covers authentication of metadata only. The offline inspector
can disclose a fixed summary after successful verification. The caller
must supply a trusted public key, reference and capture. Development
fixtures provide no key-management service or authorization policy.
Keep restore disabled on this path until key release, AEAD verification,
safe points, fencing and reseeding pass separate tests.

To roll back, stop using the inspector and the new libraries. No existing
image, control API or broker record is converted. Preserve the fixture and
schema for compatibility review.
