# Changelog

## Unreleased

- Established the Orion repository. There are no published APIs, migrations or checkpoint formats.
- Added a loopback development API for creating, listing, polling, hibernating,
  resuming and deleting modeled sandboxes. Added project scoping, bounded
  admission, idempotency and version preconditions. Real runtimes are disabled.
- Added a standalone Linux process harness with versioned control frames,
  one-time runner ownership, lease expiry and restart checks.
