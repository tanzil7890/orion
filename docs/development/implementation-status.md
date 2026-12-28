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
| 14 | Verified for the fixed component | Authenticated API, two single-use services, guest exec, stream caps, interrupt, cancellation, trap and runner death |
| 15 | Verified in memory | Explicit rewind, stateful calls, independent clones, fresh entropy and durable-checkpoint refusal |
| 16 | Verified in CI | [Reference measurements](../benchmarks/flash-baseline.md), 21,000 cycles, resource checks and tail latency gates |

The [original isolation suite](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662236542) exercises the fixture controls.
The [Flash job](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662237005) verifies the real component, control API and
runner lifecycle on an ephemeral GitHub VM. The [repository checks](https://github.com/tanzil7890/orion/actions/runs/52275386794)
cover the local model, dependency policy, release exclusion and clean builds.

## Resume development

1. Run `just bootstrap`, `just check` and `just production-check`. Run
   `just test-runner` with named Unix socket support. Run the isolated Linux
   qualification workflow on the trusted branch for real KVM testing.
2. Read the [protocol](../architecture/node-runner.md), [Flash guide](../compatibility/flash-function.md),
   [isolation profile](../security/node-hardening.md) and [ADR 0010](../adr/0010-flash-qualification.md).
3. Start Milestone 4 at package 17. Define a typed policy with version
   rejection, bounded compilation and deny-by-default checks. Keep broker
   access disabled until each broker passes its own authorization tests.

This qualification admits a single development project and an embedded
function component. Production traffic, general code, durable storage,
repository enforcement and distribution approval remain open. To roll
back, discard the disposable VM and use the original development feature.
