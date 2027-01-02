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
across the two filenames, through Milestone 8.

The Linux repository job runs `just test-postgres` separately. This uses
the Ubuntu 24.04 PostgreSQL 16 binaries and creates a private cluster for
the database integration suite. The ordinary workspace tests run the
row decoder, request hash, placement, dispatcher and launcher tests without starting
a database. The isolated suite also runs the
[retry contracts](../../tests/contract/idempotency/postgres.rs),
[delivery checks](../../tests/integration/postgres/delivery.rs) and
[post-commit process exits](../../tests/chaos/control-restart/replay.rs).
The [reservation suite](../../tests/integration/postgres/reservation.rs)
races independent sessions across organizations. The
[lease tests](../../tests/integration/postgres/placement.rs) force expiry
before commit, including a renewal that spans the original deadline.
The same private cluster runs the signed
[heartbeat](../../tests/integration/postgres/heartbeat.rs) and
[activation tests](../../tests/chaos/control-restart/reconcile.rs).
They check a populated version 4 upgrade, scoped recovery scans, private
socket framing, partitions, renewal loss and a process exit before the
receipt commits. The child slot expires without a controller.
[Migration 6 and cursor tests](../../tests/integration/postgres/pages.rs)
cover concurrent insertion, expiration, reuse and tenant isolation. The
[HTTP suite](../../tests/contract/postgres_http_test.py) repeats the
loopback contract through a peer-authenticated login, interrupts the
binary before each modeled transition and denies the login during an
outage. The signed stop suite checks withdrawal, late receipts and
ephemeral deletion. [Migration 7](../../migrations/control/0007_managed_checkpoints.sql)
and [stored lifecycle tests](../../tests/chaos/control-restart/checkpoint.rs)
exercise retained disk, scoped capture, rollback, lost replies and expiry.
Release checks exclude both dev-reconcile libraries
and the PostgreSQL HTTP model.

The isolated Linux job builds the [managed lease exercise](../../tests/conformance/runtime/flash/lease.rs)
and runs it inside the existing hardened service. It must preserve live
state across renewal, stop the original worker, demonstrate independent
expiry while the agent is paused, reject stale access to the replacement,
and fail closed after broker loss. Keep the authenticated HTTP checkpoint
suite and the separate 21,000-cycle regression run.

The same Linux job runs the [database-controlled KVM suite](../../tests/conformance/runtime/flash/recovery.py).
It starts an additional private, peer-authenticated Unix-only cluster with
the installed PostgreSQL server on the disposable image. It requires a
real server and KVM. A provisioning process creates two signing identities
and restricted database roles. The controller and node exchange signed
messages over a private socket with peer credentials. The controller exits
after launch, capture, restore and stop, before receipt acceptance. Fresh
processes must rediscover work through PostgreSQL. Guest reads must still
succeed with the database shut down under a live lease. The test restarts the
database, agent and broker during sleep, checks the signed receipt digest,
verifies restored state and fresh identities, denies a stale call and
requires a durable retirement record. A separate live agent crash must
leave storage charged after compute expiry. These failure injections are
limited to a fresh GitHub-hosted VM. See [ADR 0032](../adr/0032-managed-checkpoint-handoff.md).

The suite deliberately disconnects one client. A termination log in that test
is expected. A failed test, unsupported toolchain or missing server fails CI.

`just test-snapshot` runs the signed manifest, local storage, corruption,
concurrency, cache integration and inspector suites on macOS and Linux.
Keep the [process exit test](../../crates/orion-cas/tests/process_exit.rs)
in its own integration binary. A push job saw one entry retained after
the last reader closed. A child being spawned can briefly share an open
file description until exec, even with close-on-exec set. Isolating the
child avoids interference with the immediate eviction assertions in the
[concurrent tests](../../crates/orion-cas/tests/concurrency.rs). All pin
and capacity checks still run without retries.
Linux additionally checks the image budget against the Flash transport.
The workspace gate and hosted Mac run the portable suite without a VM
or external key service. The three manual performance tests run separately
with the [benchmark recipes](../benchmarks/snapshot-restore.md).
The Linux API job verifies private object modes and digests after stopping
both runners and the broker, then checks recovery and rejection of altered
receipts, encrypted memory, filesystem objects and live workspace data.
It publishes timing fields without guest contents or keys. This qualification
requires an actual Linux KVM host.

## Image qualification

`just check` runs the portable Rust and Python image tests. Use
`just test-image` for the focused suite. `just test-postgres` verifies the
[version 7 upgrade and concurrent catalog changes](../../tests/integration/postgres/catalog.rs),
signed HTTP promotion, withdrawal and the restricted collector. Production
checks exercise release refusal and keep archive parsers out of the node,
controller and publisher dependency graphs.

The [Linux Flash job](../../.github/workflows/orion-isolation.yml) on
`work/orion-m8-images` and manual main qualification is the hardware test.
It requires the disposable runner, pinned dependency tools and real KVM.

1. Rebuild the guest offline in a private systemd root. Compare both
   executables byte for byte and verify the pinned digest.
2. Before any tenant service starts, capture a clean template. Check
   independent VM identities and state, and refuse altered restore bytes.
3. Recompute the pinned CycloneDX inventory and run both dependency audits.
   Inspect tag and digest inputs and reject a malicious layer in the
   [build worker](../../deploy/images/builder/qualify.sh). Reject changed
   evidence and a substituted candidate before signing.
4. Run the [catalog admission test](../../tests/integration/postgres/admission.rs)
   against a private cluster using the installed PostgreSQL 16, 17 or 18
   server. The primary database suite still requires 16. Confirm the exact
   approved template reaches KVM after cold and cached node verification.
   Revoke it, deny a new pin and collect the envelope only after release.

Do not upload memory, evidence directories or credential material. The
existing performance artifact covers the separate 21,000-cycle regression
suite. Never infer build latency or public serving capacity from that suite.

## Work branch checks

Trusted pushes to the named work branches in the hardware workflow run the standard checks plus
two disposable Linux jobs. The [fixture tests](../security/node-hardening.md)
require strict service and controller policies. The [Flash probe](../compatibility/flash-function.md)
validates the external archives and locks, audits each target graph, builds
offline and checks a pinned ELF digest before launching the guest. The v2 qualification
uses a signed policy and ephemeral keys, performs a public HTTPS GET against
example.com, tests guest state across process replacement and verifies
cleanup. See [the capability guide](../security/capability-model.md).
Pull requests run repository checks and API comparison. Keep privileged
tests on newly provisioned, trusted GitHub-hosted VMs.

The repository job runs `just test-edge` and `just benchmark-edge`.
They cover offline signatures, a counted worker fixture, both clients
and release timing to a no-op backend. The production check rejects
`dev-edge`, `dev-remote` and `dev-replay` in release builds, checks the
edge dependency graph and runs both release binaries to verify refusal.
The portable tests generate ephemeral test CAs using OpenSSL. Rust tests
exercise both TLS channels. The Python client requires TLS 1.3 and ALPN.
The [private Linux exercise](../../tests/conformance/runtime/flash/recovery.py)
uses the controller's signed grant and a separate UID for each client,
edge and managed node. Require real KVM output with PostgreSQL stopped
and the controller gone. Check zero misses after a push, a drain retry
hint, exactly one cold lookup after restart, pooled connection reuse,
contiguous output, identical guest identity and counter, and rejection
after hibernate and stop. Inspect `ORION_EDGE_METRICS` for aggregate
timings. Preserve the separate 21,000-cycle lifecycle thresholds.

### Private network and replay

The [second-kernel harness](../../tests/integration/edge-node/private_hosts.py)
uses the Ubuntu runner's current kernel and matching VirtIO modules,
QEMU with KVM required, SeaBIOS, BusyBox, cpio and zstd. Only install
these in the disposable Linux workflow. The unprivileged VMM has no host
disk, shared mounts or external network. The test checks a distinct boot
ID. It runs a second edge on a point-to-point tap without a default route.
The client and node occupy the other end of the private link. This is one
physical test environment with two kernels. No physical fleet test is implied.

Require a protected journal, discard the quiescent node stream table and
reload it under the same key. Switch from a Unix edge to the remote edge
with a cursor at sequence 2. Require frames 3 and 4 and two fresh reads
under the live grant while PostgreSQL is stopped. The dispatch counters
must show no additional invocation for replay. The test also requires
orderly guest shutdown and cleanup. On a boot failure check the last
reported boot stage, matching modules, KVM and tap availability. On an
authentication failure check the separate trust pairs and clocks. Never
log credentials, cursors or guest output to diagnose a failed run.

## Apple Silicon development checks

The [Apple workflow](../../.github/workflows/orion-apple.yml) runs on main
and the named Milestone 4.1, 5, 6, 7 and 8 work branches. Its Linux job audits both target graphs
and reproduces the ARM64 cross-build. The Mac job exercises the portable
control API, verifies a native guest build in two checkout paths and signs
the local host. With virtualization it runs the hardware sequence. Without
it, the job requires the signed binary to refuse execution with exit 3.
The portable HTTP refusal tests always run. On hardware the job also
checks the Wasm launcher, authenticates native loopback HTTP calls and
runs a three-VM benchmark smoke test. `just check` includes the portable setup, parser,
deadline and cross-target dependency tests. A hosted refusal alone cannot
demonstrate a guest boot. Keep the [physical evidence](../benchmarks/flash-apple.md)
separate and repeat [the Mac instructions](../compatibility/flash-apple.md)
for changes to this path. Never route pull requests to a personal self-hosted
machine.

## Check a merge

Repository checks and the Apple workflow run on a push to main. Compare
the API against the PR base before merging. For the additional Linux
qualification on a trusted merged revision, run

```bash
gh workflow run orion-isolation.yml --ref main
gh run list --branch main --commit "$(git rev-parse origin/main)"
```

Confirm each run's head SHA and inspect the job steps. Both isolated jobs
must run on disposable GitHub hosts. Check the enforced Linux controls,
KVM boot and refusal, authenticated API, broker and database recovery, the 21,000
lifecycles, regression thresholds and subsequent development smoke test.
An ordinary green repository build alone does not cover those jobs.
