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

Trusted pushes to the named work branches in the hardware workflow run the standard checks plus
two disposable Linux jobs. The [fixture tests](../security/node-hardening.md)
require strict service and controller policies. The [Flash probe](../compatibility/flash-function.md)
validates the external archives and locks, audits each target graph, builds
offline and checks a pinned ELF digest before launching the guest. The v2 qualification
uses a signed policy and ephemeral keys, performs a public HTTPS GET against
example.com, tests guest state across process replacement and verifies
cleanup. See [the capability guide](../security/capability-model.md).
Only the standard repository checks run for pull requests. Keep privileged
tests on newly provisioned, trusted GitHub-hosted VMs.

## Apple Silicon development checks

The [Apple workflow](../../.github/workflows/orion-apple.yml) runs on main
and the trusted Milestone 4.1 branch. Its Linux job audits both target graphs
and reproduces the ARM64 cross-build. The Mac job exercises the portable
control API, verifies a native guest build in two checkout paths and signs
the local host. With virtualization it runs the hardware sequence. Without
it, the job requires the signed binary to refuse execution with exit 3.
A passing refusal still leaves the physical acceptance step open. Record
the [physical verification output](../compatibility/flash-apple.md) against
the reviewed code before closing the milestone. Never route pull requests
to a personal self-hosted machine.
