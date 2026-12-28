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

## Linux fixture and Flash

| Work package | State | Evidence |
| --- | --- | --- |
| 10 | Verified | Bounded, correlated frames, strict descriptors, ownership, stale mutations and hostile replies |
| 11 | Verified for the fixture | Two distinct empty service slots, single-use ownership, protected control socket, durable local journal and restart recovery |
| 12 | Verified for the fixture | Enforced Linux controls, negative resource-profile test, 20 isolated activations, forced failures and cleanup |
| 13 | KVM qualification | Pinned host and guest SDK, isolated toolchain, locked graphs, version and device refusal, real guest execution and rollback to the model |
| 14–15 | Partial | Fixed bounded echo, malformed frames, state retention, a second instance and explicit rewind |
| 16 | Pending | No benchmark or latency claim |

The [isolation job](https://github.com/tanzil7890/orion/actions/runs/52266108869/job/161631422679)
checks resource controls and denial of host access before dispatch. The
[Flash job](https://github.com/tanzil7890/orion/actions/runs/52266108869/job/161631423113)
executes an embedded guest in a separate transient service on an ephemeral
GitHub runner. This is independent of the HTTP API and the fixture pool.
The [repository checks](https://github.com/tanzil7890/orion/actions/runs/52266108969)
cover development, production exclusion, security and a clean release build.

## Resume development

1. Run `just bootstrap`, `just check` and `just production-check`. Use
   `just test-runner` on Linux with named Unix sockets. Tests requiring
   KVM, cgroup v2 and systemd run in GitHub Actions.
2. Review the [protocol](../architecture/node-runner.md),
   [Linux isolation evidence](../security/node-hardening.md) and
   [Flash instructions](../compatibility/flash-function.md).
3. Continue package 14. Connect the bounded operation to an approved runner
   through the runtime trait. Add per-call timeout, cancellation, stream
   limits, trap recovery and unsupported-capability tests. Then qualify the
   template semantics and performance in packages 15–16.

Production admission, durable storage, distribution terms and mandatory
repository review remain open. No workload routes to Flash through the
control API. Roll back by stopping the disposable services, preserving any
ambiguous journal for review and disabling the qualification job. The
original development API requires no new toolchain, database or migration.
