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

The [local host](../compatibility/flash-apple.md) uses a native ARM64 guest
and a separate Apple entitlement. The [Mac build](https://github.com/tanzil7890/orion/actions/runs/52656673161/job/162954684805) checks the
portable API, host tests, signing, image reproducibility and refusal when
virtualization is missing. The first build rejected a cross-compiler digest.
Each compiler host now has its own checked image pin. The signed entitlement
reader now asks for XML explicitly after the default display failed to parse.
All 172 registry packages in the native host lock match existing Linux host
pins. The guest locks are identical. The [dependency job](https://github.com/tanzil7890/orion/actions/runs/52656673161/job/162954684473)
checks the ARM64 host and guest graphs. The [isolated Linux run](https://github.com/tanzil7890/orion/actions/runs/52656070412/job/162952701007)
covers the shared VM sequence alongside the existing service regression tests.
The editing environment denied runner socket creation and had no KVM device.
The Linux workflow supplies the independent positive evidence.

**Milestone 4.1 remains open for physical verification.** The hosted Mac
reported `kern.hv_support=0`. Before merge, run `just flash-mac` from the reviewed
checkout on an Apple Silicon Mac. Record the revision, OS, image SHA-256,
rewind, module results, measurements and final native pass. This does not
require a Linux installation on the laptop. Linux CI remains mandatory
for the Linux service, brokers, isolation and persistent checkpoints.

## Resume development

1. Run `just bootstrap`, `just check` and `just production-check`. Run
   `just test-runner` with named Unix socket support. Run the isolated Linux
   qualification workflow on the trusted branch for real KVM testing.
2. Read the [protocol](../architecture/node-runner.md), [Flash guide](../compatibility/flash-function.md),
   [isolation profile](../security/node-hardening.md) and [ADR 0010](../adr/0010-flash-qualification.md).
3. Close the physical Mac gate above. Then start Milestone 5 at package 22. Design the manifest, pinning and
   eviction rules for a local content-addressed store. Reuse the tested
   image codec and keep the one-use restore and exposure barriers.

The development profile requires a live control plane and the original
host key. Persistent control state, general Linux workloads, remote
recovery, release approval and repository enforcement remain open.
Discard the disposable VM and use the default model to roll back.
