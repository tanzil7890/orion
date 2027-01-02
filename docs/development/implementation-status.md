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
and process-local snapshots. The lifecycle service stays modeled.
[Native HTTP](../adr/0033-private-apple-http.md) invokes a fresh VM per
trusted module. Linux
retains the isolated service, authenticated execution and brokered recovery.

## Milestone 5 handoff

**Milestone 5 is verified for same-host Linux Flash v2 development.**
[Revision 9c883af](https://github.com/tanzil7890/orion/commit/9c883afd6b98672295fb4e301f8e1028da549de6)
passed the [KVM recovery and 21,000-cycle job](https://github.com/tanzil7890/orion/actions/runs/52710757756/job/163132113740),
[isolation tests](https://github.com/tanzil7890/orion/actions/runs/52710757756/job/163132114050)
and [workspace checks](https://github.com/tanzil7890/orion/actions/runs/52710757988/job/163132114575).
The physical M3 also passed `just test-mac`, including a real VM boot.
Its snapshots remain process-local.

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
   synthetic opaque chunks.
2. **Package 23** connects the [one-use encrypted container](../adr/0016-one-use-encrypted-checkpoints.md)
   to the Flash v2 broker. The [frozen fixture](../../tests/contract/snapshot-format/encrypted-v1.json)
   and [interruption tests](../../tests/chaos/snapshot-commit/interruption.rs)
   passed in both debug and release builds on the M3 alongside the other
   snapshot tests (52 total per build). The authenticated KVM test stopped
   both runners and the broker, checked the sealed files and then restored
   the counter, workspace and signing revocation. Both identity values
   changed. Separate attempts with an altered receipt, memory object,
   filesystem object or live file failed and left no lineage after deletion.
   See [the measurement report](../benchmarks/snapshot-restore.md)
   for cache, transfer, publication and consumption costs.
3. **Regressions** include `just test-mac`, `just security`, clean
   `just release-check`, schema compatibility and [Linux CI](ci.md).
   Preserve the Linux process tests, AppArmor, namespace and cgroup checks,
   capability denials, authenticated API recovery and 21,000 KVM cycles.
   The current same-host recovery needs a live control plane, the original
   host key and the local workspace. Keep unsupported backends disabled.

Production database failover, general Linux workloads, production isolation,
release approval, license selection and repository enforcement remain open.

## Milestone 6 handoff

**Milestone 6 is complete for one-region development with a single
enrolled Linux Flash v2 node.** The PostgreSQL HTTP model remains
separate from private VM execution. The starting revision is [83235a2](https://github.com/tanzil7890/orion/commit/83235a269cc77b721c625c8d08a1a6547cda6ed1).
It includes the merged snapshot and dependency changes. The SHA-2 upgrade
initially failed generated notice checks and required a new Linux host
consumer lock. After regeneration the [merged KVM run](https://github.com/tanzil7890/orion/actions/runs/52714943407/job/163146110550)
passed authenticated recovery, four corruption cases, cleanup and all
21,000 lifecycle checks. Both guest image digests stayed pinned.

- [x] [Initial schema and expansion](../../migrations/control) with scoped
  foreign keys, migration checksums, concurrent installation and a
  previous-schema fixture. Old reads and inserts survive expansion.
- [x] [Transactional repositories](../../crates/orion-store/src/repository.rs)
  persist validated metadata and pollable operations. Authorization is
  supplied by the caller. See [ADR 0017](../adr/0017-postgres-metadata-authority.md)
  and the [control metadata guide](../architecture/control-plane.md).
- [x] For package 24, PostgreSQL 16.16 on the M3 passed four store unit tests and 17
  [live integration tests](../../tests/integration/postgres) with
  `just test-postgres`. The launcher also passed three Python tests.
  Initial fault tests exposed a pending operation left behind on delete,
  excessive database grants and a misclassified disconnect. Regression
  tests cover all three, rollback after a failed second write, direct row
  security, connection reuse and concurrent version conflicts.
- [x] Package 25 extends [8688209](https://github.com/tanzil7890/orion/commit/8688209b66d4d3ebc4f63dd6fbc2019ce8c3a8c8)
  with [durable retry keys](../../crates/orion-store/src/idempotency.rs),
  [operation history](../../crates/orion-store/src/operations.rs) and
  [database delivery](../../crates/orion-store/src/outbox.rs). Read
  [ADR 0018](../adr/0018-transactional-outbox.md) before changing
  transaction boundaries, lease deadlines or retry retention.
- [x] On the M3, `just test-postgres` passed 10 portable checks and 36
  live tests on PostgreSQL 16.16. The [restart tests](../../tests/chaos/control-restart/replay.rs)
  exit after request commit and after consumer commit. A retry recovers
  the same operation. Reclaiming an event produces one durable effect.
  A deferred constraint failure leaves all writes rolled back. Review
  identified a claim that could expire while waiting for a sandbox lock.
  The [delivery tests](../../tests/integration/postgres/delivery.rs)
  check expiry at the write, stale fences, scope, duplicate delivery,
  cancellation and uncertain operations.
- [x] Package 26 extends [f158f6c](https://github.com/tanzil7890/orion/commit/f158f6c9bbf8478cc26a6006202c28e54f43ef64)
  with [pure placement](../../crates/orion-placement/src),
  [shared capacity accounting](../../crates/orion-store/src/placement.rs)
  and [scoped leases](../../crates/orion-store/src/leases.rs).
  The HTTP admission check and scheduler share the qualified Linux Flash slot
  limits. Read [ADR 0029](../adr/0029-regional-reservations.md) before
  changing ownership or expiry.
- [x] On the M3 with PostgreSQL 16.16, `just test-postgres` passed 18
  portable checks and 59 live tests. [Concurrent reservations](../../tests/integration/postgres/reservation.rs)
  proved one winner for the last CPU, memory, disk and slot allowance
  across four sessions. A failed assignment rolled back both fences and
  the capacity charge. Tests also cover project spread, drain, stale
  observations, a populated version 3 upgrade and post-expiry cleanup.
  Three regression cases first reproduced a renewal extending past the
  original deadline, a phase-only failure that retained authority and
  excess assignment-column insert grants. All three passed after fixes.
- [x] Package 27 extends [b80f58b](https://github.com/tanzil7890/orion/commit/b80f58b763bb33fa0c1fce4332b7ba2606efe5be)
  with [signed registration and heartbeat](../../crates/orion-store/src/nodes.rs),
  [bounded activation](../../services/orion-node/src/activation.rs) and
  [control reconciliation](../../services/orion-control/src/wiring/reconcile.rs).
  See [ADR 0027](../adr/0027-node-recovery.md) for trust and expiry.
- [x] PostgreSQL 16.16 on the M3 passed 18 portable checks, 68 live store
  tests and nine [recovery tests](../../tests/chaos/control-restart/reconcile.rs).
  The [exit test](../../tests/chaos/control-restart/restart.rs) interrupted
  control and node after launch, found the same live child, verified one
  dispatch, and reclaimed capacity after independent expiry and the margin.
  This process fixture runs no guest code. The signed socket test caught
  macOS rejecting a timeout option after peer close. The final frame now
  drains nonblocking within the original deadline.
- [x] Regression tests reproduced and verified fixes for heartbeat expiry
  during a write, missed automatic Flash selection on restart and a dropped
  renewal being mistaken for a confirmed extension. The
  [migration tests](../../tests/integration/postgres/heartbeat.rs) keep
  populated version 4 reservations separate from enrolled nodes.
- [x] The follow-up to [PR 10](https://github.com/tanzil7890/orion/pull/10)
  adds [versioned stop and ephemeral deletion](../../tests/chaos/control-restart/stop.rs).
  An interrupted withdrawal cannot renew or release an uncertain writer.
  [ADR 0030](../adr/0030-managed-flash-leases.md) records broker proof,
  worker expiry and process identity requirements.
- [x] [Migration 6](../../migrations/control/0006_sandbox_pages.sql),
  [scoped cursors](../../tests/integration/postgres/pages.rs) and
  [PostgreSQL HTTP mode](../adr/0031-postgres-development-http.md).
  The [process tests](../../tests/contract/postgres_http_test.py) interrupt
  the modeled create, hibernate, resume and delete transitions. They check
  durable retry identity, optimistic concurrency, cursor continuity,
  connection loss, recovery and deduplicated event delivery.
- [x] On the M3, PostgreSQL 16.16 passed 18 portable checks, 75 live
  store tests, 13 recovery tests and two HTTP integration tests including
  seven loopback cases. The Mac suite passed 118 Rust tests, 35 Python
  tests, the signed hardware VM exercise and five custom module cases
  included in the Python total. All 52 snapshot checks passed.
  `just dev-postgres` served readiness and an authenticated list and
  shut down with its private cluster. See [local setup](local-development.md#postgresql-http-model).
- [x] [8e4cea0](https://github.com/tanzil7890/orion/commit/8e4cea0f6c0303dbf2ad051d75ed5f21bf21125b)
  passed [signed renewal, stop, expiry, fenced replacement, broker loss
  and 21,000 KVM lifecycles](https://github.com/tanzil7890/orion/actions/runs/53046577172/job/164258576620).
  The separate [runner isolation job](https://github.com/tanzil7890/orion/actions/runs/53046577172/job/164258576281)
  verified recovery after node and runner loss. On the same revision the
  [physical M3](../benchmarks/flash-apple.md#milestone-6-regression-on-the-m3)
  passed 1,000 VM lifetimes and 100,000 warm Wasm calls without failures.
- [x] [Migration 7](../../migrations/control/0007_managed_checkpoints.sql) and
  [signed capture and restore tests](../../tests/chaos/control-restart/checkpoint.rs)
  passed with PostgreSQL 16.16 and a controlled slot. Rollback preserves
  the sleeping writer's disk charge. An unproven exit cannot release it.
- [x] The [broker's independent writer record](../../services/orion-broker/src/managed.rs)
  passed portable restart, tamper, exclusive ownership, interrupted
  transition and retirement tests. See [ADR 0032](../adr/0032-managed-checkpoint-handoff.md).
- [x] At [d48f76d](https://github.com/tanzil7890/orion/commit/d48f76d636d8ae1f73d6b9e66180bc6f601369db),
  the [isolated KVM run](https://github.com/tanzil7890/orion/actions/runs/53052390378/job/164277639877)
  used PostgreSQL 18.7 on Ubuntu 26.04 x86-64. The
  [recovery suite](../../tests/conformance/runtime/flash/recovery.py)
  exited the controller after start, hibernate, resume and stop, before
  database acknowledgment. Guest reads continued under the existing
  lease with PostgreSQL shut down. The next controller discovered the
  same live writer. The signed checkpoint survived database, agent and
  broker restart. One-use resume preserved the counter, refreshed both
  identities and denied the old lease. Stop removed data before explicit
  deletion. Killing the agent during a second launch left the VM
  unavailable and storage charged even after compute expired.
- [x] The same run passed all 21,000 stateful lifecycles and the existing
  latency budgets on Linux 7.0.0-1021-aws. Median batch p95 was 2.461 ms
  for clone, 0.228 ms for first execution, 0.535 ms for rewind and
  14.744 ms for termination. These are the separate template regression
  measurements, excluding PostgreSQL and checkpoint handoff.
- [x] [Linux repository checks](https://github.com/tanzil7890/orion/actions/runs/53052390373/job/164277639813)
  passed migration 7, broker replay and failed cleanup, concurrent
  withdrawal and the PostgreSQL 16.16 suite. Locally the M3 passed
  18 portable database checks, 76 live store, 16 recovery and two HTTP
  tests, plus 53 snapshot checks. The [physical M3 regression](../benchmarks/flash-apple.md#managed-recovery-revision)
  ran 1,000 VM lifetimes and 100,000 warm Wasm calls with zero failures.

Production serving, fleet failover, cross-host storage, recovery after
loss of trusted disk state and automatic quarantine repair are unqualified.
Keep the HTTP model separate from the managed VM path.

## Milestone 7 handoff

**Milestone 7 is verified for private Linux Flash v2 development.**
The starting point is
[the Milestone 6 merge](https://github.com/tanzil7890/orion/commit/1d08d39eea576480640a1fa3923191d9b8b845cd).
The [routing guide](../architecture/data-plane-routing.md) and
[ADR 0019](../adr/0019-short-lived-route-tokens.md) describe the same-host
Linux scope. The HTTP model, Apple VM launcher and Linux lifecycle
benchmarks remain separate.

- [x] Portable checks cover signed exec-only routes, expiry and key
  rotation, scoped PostgreSQL admission, bounded replay, disconnects,
  flow control, caller limits and both preview clients. Use
  `just test-edge`, `just test-postgres` and `just benchmark-edge`.
- [x] At [cd71fc9](https://github.com/tanzil7890/orion/commit/cd71fc9e447965f9648780e61e1661c51de32920)
  package 28 passed the [Linux repository checks](https://github.com/tanzil7890/orion/actions/runs/53063597784/job/164314221728).
  The physical M3 also passed the signed Flash VM run, 76 live store,
  19 reconciliation, two HTTP and 53 snapshot tests. The
  [offline benchmarks](../benchmarks/edge-dispatch.md) exclude guest work.
  Regression tests cover clock rollback, reordered quota updates,
  revocation during worker inspection and drain during a directory miss.
- [x] Package 29 passed the [Linux KVM exercise](https://github.com/tanzil7890/orion/actions/runs/53063597764/job/164314221896).
  With PostgreSQL stopped and the controller gone, the Python preview
  verified counter, stdin, stdout, stderr, exit and pending cancellation.
  A 16-byte window split the guest identity. After drain and process
  replacement the client received sequences 3 and 4 without repeating
  the call. The new edge fetched one signed route and reused the same
  connection. The VM retained its identity and counter. Withdrawal
  blocked new grants and both previous credentials were refused.
  The separate [isolation job](https://github.com/tanzil7890/orion/actions/runs/53063597764/job/164314222236)
  and all 21,000 lifecycle checks passed. The TypeScript preview is
  covered by the portable socket contract. The live KVM exercise uses Python.

### Private routing and native HTTP

[PR #14](https://github.com/tanzil7890/orion/pull/14) extends
[the same-host merge](https://github.com/tanzil7890/orion/commit/cca7d7ec1f27add72ab41cfbcdd36a71fdb83507).
The following evidence covers [`703225c`](https://github.com/tanzil7890/orion/commit/703225c0e88a36c5e431963fd94f66ab38a97afa).

- [x] On a physical Apple M3 running macOS 26.5.2 with virtualization
  enabled, `just test-mac` verified signing, guest rewind, fresh identity,
  100 warm calls returning 42 and a fresh VM returning −41.
  `just test-mac-http` passed eight protocol tests and ten hardware calls
  including guest rejection of malformed Wasm, an import and an infinite
  loop. The [authenticated curl example](../compatibility/flash-apple.md#4-run-the-native-loopback-http-api)
  returned 42. All [300 timed requests](../benchmarks/flash-apple.md#native-http-follow-up)
  returned 42 as well. The lifecycle and PostgreSQL HTTP models remain separate.
- [x] The [replay suite](../../tests/chaos/stream-reconnect/durable.rs)
  covers process loss, uncertain dispatch, expiry, tamper, key mismatch,
  file substitution and storage limits. Recover only completed frames
  and delivery state on the same boot with a trusted local disk and key.
  A failed write after an effect must block further replies.
- [x] The [KVM exercise](https://github.com/tanzil7890/orion/actions/runs/53249984472/job/164904786278)
  distinguished two boot IDs on one disposable runner. After a local
  client consumed sequences 1 and 2 the node reloaded its encrypted
  registry. A new private edge in a diskless Linux VM served sequences
  3 and 4 over two independently pinned TLS 1.3 links. With PostgreSQL
  offline the node accepted three requests and dispatched just two new
  guest calls, confirming the same identity and counter. The live worker
  remained on its node. The separate 21,000-cycle regression suite passed.
- [x] `just production-check` checks the release build exclusions and
  invokes the release binaries to verify refusal of development listeners.
- [ ] Public production access requires G5, including production identity
  and key custody, independent multi-node recovery and load tests,
  restricted staging security assessment, incident drills and signoff.
  Fleet failover, replicated replay, general-purpose shells and a native
  Mac lifecycle service remain outside this qualification.

A subsequent review found a timing gap after a slow lookup and a reload
race while a cancelled worker callback remained active. The regression
test reproduced an accepted reload after cancellation. At `0efbfa5`,
`just test-edge` verified that both transports share a single lookup
and forwarding budget, reload refuses active callbacks even after pruning,
and a disconnect before the TLS greeting is classified as unavailable.

Review the [drain runbook](../operations/edge-drain.md) before changing
edge policy. Keep the [two TLS roles](../adr/0036-private-edge-ingress.md)
separate and reconcile ambiguous calls without repeating a start.

## Milestone 8 handoff

**Packages 30–33 are verified for one private Linux x86-64 Flash v2
bundle.** See the [image pipeline](../architecture/image-pipeline.md),
[supply chain](../security/supply-chain.md) and
[catalog decision](../adr/0037-development-template-catalog.md).

- [x] Resolve tags to exact manifests in staged OCI layouts. Check Linux
  architecture, descriptors, compression, path conflicts and expansion
  limits. Never execute an image command or extract a layer on a host.
- [x] At [`291fd94`](https://github.com/tanzil7890/orion/actions/runs/53262770053/job/164945327944)
  the offline rebuild matched the pinned guest byte for byte. The KVM
  probe scanned pre-capture memory, refused altered input and checked
  clean counters and independent identities in two guests. The separate
  21,000-cycle regression suite passed its existing latency budgets.
- [x] At [`3fb8dfb`](https://github.com/tanzil7890/orion/commit/3fb8dfbad2219b9b78c44289ab7b87711b846c45),
  the [Linux hardware job](https://github.com/tanzil7890/orion/actions/runs/53263404452/job/164947323055) checked the 239-component pinned
  inventory, both audits, compatibility and provenance. It rejected a
  malicious layer and tampered evidence before issuing a signed revision.
  The scoped API published it. A committed pin covered cold and cached
  node verification and a real KVM restore. Revocation blocked further
  admissions and collection preserved the envelope until release.
- [x] The [repository job](https://github.com/tanzil7890/orion/actions/runs/53263404595/job/164947323356) checked migration 8, role
  separation, rollback, concurrent retention and signed HTTP mutations
  across restart. The private PostgreSQL 16 suite passed 82 store,
  19 reconciliation and 2 HTTP integration tests. The release check
  excluded the development image, signing and admission modes.
- [ ] Light templates need the experimental compatibility gate.
  No registry fetch, arbitrary image execution, standard lifecycle
  integration, production signing or public admission is enabled.
  The supervisor, signing process and node probe rely on a single
  disposable runner. Recovery and terminal replay still require trusted
  local state. Independent fleet, security and operations gates remain open.

### Regression notes

A parallel replay test sometimes saw a lock inherited during child startup.
The process-loss cut now runs in a separate test executable. A controller
crash could also leave an outbox lease valid beyond the old polling window.
A delayed inbox insert reproduced this case. The test waits for the observed
lease only for claims held by interrupted dispatchers and verifies delivery
and deduplication. Both fixes preserve the runtime locks and lease duration.

Concurrent private clusters exhausted local disk space during validation.
The disposable launcher now checks the server exit code, compresses WAL
and uses a 256 MiB checkpoint target. These settings apply only to the
temporary cluster. A sequential rerun passed all three suites and shut
down cleanly. Allow extra space for databases, WAL and compiler output.

### Next work package

**Milestone 9, package 34 — volume classes and exclusive writer leases.**
Read section 37, the [placement lease](../../crates/orion-store/src/leases.rs),
[managed checkpoint handoff](../adr/0032-managed-checkpoint-handoff.md)
and [outage runbook](../operations/database-failover.md). Start with ADRs
0022 and 0023, `api/proto/orion/v1/volume.proto`, `crates/orion-volume`
and a new additive migration. Distinguish local from regional durability.
Require a storage-enforced fence before attach. Race two writers, detach,
expiry and stale callbacks before starting journal and barrier work.
Do not advertise multi-writer storage or independent machine recovery.

Keep `just test-image`, `just test-postgres`, `just test-snapshot`,
`just test-edge`, `just benchmark-edge`, `just test-mac`, `just security`,
`just production-check` and the clean `just release-check` green. Preserve
[Linux isolation and KVM](ci.md#work-branch-checks) and API compatibility.
