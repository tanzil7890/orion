# Implementation status

The original GitHub repository had no branches or files. Work package numbers
refer to the handbook, independent of GitHub pull request numbers.

| Work packages | Verified scope | Reproduce |
| --- | --- | --- |
| 1–3 | Workspace, policy, clean build, CLI, CI, generated inventory and unsigned manifest | `just bootstrap`, `just check`, `just security`, `just release-check` |
| 4–5 | ID validation, limits, safe errors, legal transitions, stale events, cancellation and terminal operations | `cargo test --locked -p orion-domain -p orion-state-machine` |
| 6 | Deterministic model, bounded output, failure injection, clone and rewind, release exclusion | `cargo test --locked -p orion-runtime-fake`, `just production-check` |
| 7 | OpenAPI request generation, descriptor lint and build, API compatibility checks | `just verify-generated`, `cargo test --locked -p orion-api-types` |
| 8–9 | Loopback HTTP, scoped in-memory reconciliation, idempotent mutations, preconditions and stable pages | `just test-contract`, `cargo test --locked -p orion-application` |

The V1 development profile models only fixture operations. The API has no
public release baseline yet. No production backend or guest dependency is
pinned. There is no customer data, persistent store or qualified hardware
benchmark. The project owner still needs to decide distribution terms.
Repository rules for protected main and mandatory review remain unverified.
See [CI](ci.md) for the checks to require. No development key is trusted in
production. The current local host lacks KVM and a mounted cgroup v2 hierarchy.
