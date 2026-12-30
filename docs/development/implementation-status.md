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

## Signed capabilities and Flash v2

| Work package | Development evidence |
| --- | --- |
| 17 | Versioned signed policy, immutable activation and route bindings, malformed frames and replay rejection |
| 18–19 | Descriptor-relative read, mount authorization, concurrent link replacement, crash barriers and quotas |
| 20 | Public address checks for IPv4 and IPv6, pinned TLS request, mixed address and redirect rejection |
| 21 | Typed byte-count tool, development reference signing, revocation, tainted copy and snapshot denial |
| Flash v2 extension | Customer Wasm inside KVM, encrypted same-host VM state, new identity and restored files across replacement of both workers and broker |

See [the v2 job](https://github.com/tanzil7890/orion/actions/runs/52632298906/job/162873470573), [workspace checks](https://github.com/tanzil7890/orion/actions/runs/52632299040) and
[the deployment and API guide](../security/capability-model.md).
The restricted service initially denied the file-open syscall. The broker
now handles its absence using a flat descriptor-relative name, no-follow
and a mount identity check. The first capture also required a writable
private staging directory. The complete API test repeats both cases.

The [original isolation suite](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662236542) exercises the fixture controls.
The [Flash job](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662237005) verifies the real component, control API and
runner lifecycle on an ephemeral GitHub VM. The [repository checks](https://github.com/tanzil7890/orion/actions/runs/52275386794)
cover the local model, dependency policy, release exclusion and clean builds.

## Apple Silicon development

**Milestone 4.1 is complete for the local developer command.** On a physical
Apple M3 running macOS 26.5.2, both clean builds of
[`31c71b7`](https://github.com/tanzil7890/orion/commit/31c71b79ff211928afaf778dea283cefcf902ad3)
matched the pinned ARM64 image. The signed worker booted, restored the
counter to 1 with fresh identity, rejected bad and looping modules, returned
42 on 100 warm calls and returned −41 in another process. See the
[physical acceptance record and 1,000-VM benchmark](../benchmarks/flash-apple.md).
Follow the [Mac guide](../compatibility/flash-apple.md) for setup and
[local commands](local-development.md#apple-silicon).

The [hosted Mac](https://github.com/tanzil7890/orion/actions/runs/52682614932/job/163040081727)
covers compilation, signing, image reproducibility and refusal without
virtualization. Separate compiler-host pins account for different ARM64
outputs. Both [Apple dependency graphs](https://github.com/tanzil7890/orion/actions/runs/52682614932/job/163040081492)
and [Linux isolation and KVM](https://github.com/tanzil7890/orion/actions/runs/52682615004)
are checked independently. The standalone Mac worker runs trusted fixtures
and process-local snapshots. The Mac HTTP server remains a model. Linux
retains the isolated service, authenticated execution and brokered recovery.

## Milestone 5 handoff

**Package 22 is verified for local development. Milestone 5 remains open.**
The starting revision is [the merge of PR #8](https://github.com/tanzil7890/orion/commit/9ac52d53929b9fa73f07a74b33f0fb3eb95d3af9).
Check `git status -sb` and `git rev-parse HEAD origin/main` after fetching.
Read handbook sections 14, 15, Milestone 5 and 37.3 alongside
[the architecture](../../ARCHITECTURE.md) and [runner protocol](../architecture/node-runner.md).

1. **Package 22** adds a [signed manifest and inspector](../architecture/snapshot-format-v1.md),
   [scoped artifact port](../../crates/orion-artifacts/src/store.rs) and
   [local origin and cache](../../crates/orion-cas/src/lib.rs).
   See [ADR 0014](../adr/0014-versioned-signed-snapshots.md),
   [ADR 0015](../adr/0015-content-addressed-local-cache.md) and the
   [corruption procedure](../operations/snapshot-corruption.md).
   On the physical Apple M3, `just test-snapshot` passed all 35 tests.
   The nine concurrency and capacity tests passed 25 consecutive runs.
   Coverage includes process exit during upload, independent locks, quota
   exhaustion, corruption quarantine, rejection of writable published files,
   wrong tenant and fence, cold fill and offline cache hits. These tests use
   synthetic opaque chunks. No VM has been restored through this format.
2. **Package 23** builds on that contract. Reuse
   [the image codec](../../crates/orion-runtime-flash/qualification/image.rs)
   and [the existing envelope](../../services/orion-broker/src/store.rs).
   Preserve the [broker checks](../../services/orion-broker/src/service.rs),
   lease and tenant binding, one-use consumption and secret exposure barriers.
   Add key management in `crates/orion-crypto`, quiescence, two-phase publication,
   authorization and compatibility checks before mapping, and reseeding.
   Prove the round trip after runner replacement. Reject wrong tenants,
   unsupported formats and partial commits. Maintain golden fixtures and
   separate cache-hit, miss and remote-fetch measurements.
3. **Regressions** include `just test-mac`, `just security`, clean
   `just release-check`, schema compatibility and [Linux CI](ci.md).
   Preserve the Linux process tests, AppArmor, namespace and cgroup checks,
   capability denials, authenticated API recovery and 21,000 KVM cycles.
   The current same-host recovery needs a live control plane, the original
   host key and the local workspace. Keep unsupported backends disabled.

Persistent control metadata, general Linux workloads, production isolation,
release approval, license selection and repository enforcement remain open.
