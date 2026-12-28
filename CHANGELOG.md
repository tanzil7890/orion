# Changelog

## Unreleased

- Established the Orion repository. There are no published APIs, migrations or checkpoint formats.
- Added a loopback development API for creating, listing, polling, hibernating,
  resuming and deleting modeled sandboxes. Added project scoping, bounded
  admission, idempotency and version preconditions. Runtime routing stays disabled.
- Added a standalone Linux process harness with versioned control frames,
  one-time runner ownership, lease expiry and restart checks.
- Qualified disposable Linux runner services under enforced quotas, separate
  identities and namespaces, including hard expiry and restart recovery.
- Added a pinned Orion Flash KVM probe for an embedded echo guest, independent
  counters and explicit in-memory rewind.
