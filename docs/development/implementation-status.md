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

## Linux boundary and next work

| Package | Evidence | Open requirements |
| --- | --- | --- |
| 10 | `cargo test --locked -p orion-protocol` checks a bounded versioned protocol, malformed frames, identity and response matching | Real artifact descriptors and approved guest metadata remain outside this development schema |
| 11 | `just test-runner` on Linux checks disposable fixture processes, authenticated peers, crash handling and 20 teardown cycles. `cargo test --locked -p orion-node --features dev-fake` exercises journal recovery | Activation runs in the process harness. No production mounts, cgroups or namespace objects exist to reclaim |
| 12 | `cargo run --locked -p orion-node -- doctor` rejects admission. Lease expiry, stale commands and resource-limit setup run in the fixture harness | Dedicated host tests for cgroups, CPU, memory, PIDs, I/O, namespaces, syscall filtering, filesystem and network isolation |

The device probes are read-only. A negative admission result is expected.
The workspace could run loopback HTTP and Unix socket pairs. Its restrictions
prevented creation of a named Unix listener. GitHub's unprivileged Linux
runner executed the two-process suite. The local advisory database download
was unavailable. The GitHub security job ran the advisory and license scans.

## Resume development

1. Check out the implementation branch, run `just bootstrap`, `just check`
   and `just production-check`. Review both GitHub checks on the same commit.
2. Reproduce `just test-runner` on an unprivileged Linux development host.
   Inspect the [protocol](../architecture/node-runner.md) and
   [node hardening requirements](../security/node-hardening.md).
3. Complete packages 11–12 on a dedicated, authorized Linux test host. Use
   delegated test-only controllers. Verify quota accounting, credential
   isolation and complete cleanup after forced failure. Keep real admission
   closed until the isolation evidence is reviewed.
4. Only then begin package 13, pinning and probing the first real runtime.
   Performance measurements start on that host. Modeled timings do not
   estimate real sandbox latency.

Rollback for this branch is to stop the local binaries, preserve any ambiguous
journal for inspection, and revert the affected commit. There are no schema
migrations, external cloud resources, or shared tenant records.
