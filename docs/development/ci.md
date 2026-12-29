# Verification

Run `just check` with Python 3.11+ and Rust installed. Run `just security`
with cargo-deny 0.22.3 and gitleaks 8.24.3. This second gate needs access to
the advisory database. Only unpublished workspace packages are private for
the license scan. There is no Orion license decision yet. CI runs both gates
with read-only permissions. The product naming policy uses one digest per
reserved lowercase word. Preserve legal notices and dependency metadata.

From a clean checkout `just release-check` builds a version-only release
binary and writes target/development.json. Treat checksums as development
evidence only. The qualification target is x86_64-unknown-linux-gnu.
Require the checks and owner review in repository settings before a release.

CI also runs `just test-runner` on an unprivileged Linux runner and
`just production-check` to guard debug-only dependencies. The first API
introduction has no previous schema on main. Later comparisons use the base
commit. A deliberate deletion and a stale generated fixture must be rejected.
The handbook progress checker compares the work list and handoff sections
across the two filenames.

## Work branch checks

Trusted pushes to the three named work branches in the hardware workflow run the standard checks plus
two disposable Linux jobs. The [fixture tests](../security/node-hardening.md)
require strict service and controller policies. The [Flash probe](../compatibility/flash-function.md)
validates the external archives and locks, audits each target graph, builds
offline and checks a pinned ELF digest before launching the guest. The v2 qualification
uses a signed policy and ephemeral keys, performs a public HTTPS GET against
example.com, tests guest state across process replacement and verifies
cleanup. See [the capability guide](../security/capability-model.md).
Only the standard repository checks run for pull requests. Keep privileged
tests on newly provisioned, trusted GitHub-hosted VMs.
