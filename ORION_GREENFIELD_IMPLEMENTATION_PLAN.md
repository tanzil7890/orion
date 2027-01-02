# Orion — Greenfield Agent Compute Platform: Implementation Handbook

> **Repository target:** a new, empty, standalone repository named `orion`
> **Product name:** **Orion**
> **Document role:** Repository-root engineering plan, architecture contract, and ordered development backlog
> **Planning mode:** Greenfield. This plan assumes an empty repository and was prepared **without inspecting or depending on any existing Orion or private project repository**.
> **Research baseline:** November 30, 2026 (upstream capability review; exact release pins established during implementation)
> **Primary objective:** Build a production-grade, low-latency, multi-tenant agent-compute platform that starts like a function but can behave like a persistent computer.

---

## Current implementation

| Milestone | State | Evidence |
| --- | --- | --- |
| 0 · Foundation | Development checks pass. Repository protection and owner decisions remain open | Rust workspace, CI, dependency scans and unsigned manifest |
| 1 · Modeled lifecycle | Verified in development | Authenticated loopback API, retry safety, state transitions and conformance |
| 2 · Linux node and runner | Complete for the development fixture | [20 isolated activations, enforced limits, fault injection and restart recovery](https://github.com/tanzil7890/orion/actions/runs/52266108869/job/161631422679) |
| 3 · Orion Flash | Complete for the fixed development component | [Two authenticated KVM slots and 21,000 template cycles](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662237005) · [timings](docs/benchmarks/flash-baseline.md) |
| 4 · Capability brokers | Complete for Flash v2 development | [Signed capabilities, customer Wasm and same-host checkpoint recovery](https://github.com/tanzil7890/orion/actions/runs/52632298906/job/162873470573) · [operator guide](docs/security/capability-model.md) |
| 4.1 · Apple Silicon | Complete for local development on the tested M3 | [Physical run and timings](docs/benchmarks/flash-apple.md) · [Mac instructions](docs/compatibility/flash-apple.md) |
| 5 · Local CAS and durable snapshots | Complete for same-host Linux Flash v2 development | [Signed format and storage tests](docs/architecture/snapshot-format-v1.md) · [recovery limits](docs/operations/snapshot-corruption.md) |
| 6 · Persistent control plane | Complete for one-region development with same-node Linux Flash v2 recovery | [Database tests and next package](docs/development/implementation-status.md#milestone-6-handoff) |
| 7 · Regional edge | Verified for private Linux Flash v2, including a second edge kernel and local terminal replay | [Execution path](docs/architecture/data-plane-routing.md) · [qualification](docs/development/implementation-status.md#milestone-7-handoff) |
| 8 · Images and templates | Verified for a pinned private Linux Flash v2 bundle | [Image pipeline](docs/architecture/image-pipeline.md) · [tests and limits](docs/development/implementation-status.md#milestone-8-handoff) |
| 9–15 · Volumes through general availability | Pending | Production recovery, storage, workloads and service-level objectives remain open |

The [implementation tracker](docs/development/implementation-status.md) lists
repeatable checks. Section 32 marks work packages. Section 37.9 records
the next gate. The original empty-project setup below is historical guidance.
For this checkout, start with [local development](docs/development/local-development.md).

## 0. How to Use This Document

Place this file at the root of the newly created `orion` repository as `ORION_GREENFIELD_IMPLEMENTATION_PLAN.md`. It is the only required starting artifact. No existing source, infrastructure, or repository is needed. Start with Section 0.3, then the ordered milestones in Section 24 and the pull-request workbook in Section 37.

Every contributor or coding agent must read this document before changing Orion. Work must proceed in the milestone order defined here unless an Architecture Decision Record explicitly changes the sequence.

This is not a suggestion list. It establishes:

- the target architecture;
- the repository boundaries;
- the public contracts;
- the security and reliability invariants;
- the implementation sequence;
- the release gates that prevent partially safe code from being mistaken for production-ready code.

### 0.1 Greenfield assumption

No existing source tree, configuration, migration, or API is assumed. If files already exist when this plan is introduced:

1. Do not overwrite or delete them automatically.
2. Compare them with the proposed ownership boundaries in this document.
3. Record any conflict in an ADR.
4. Migrate using additive changes and compatibility shims.
5. Remove old paths only after conformance tests prove equivalence.

### 0.2 Mandatory implementation discipline

For each milestone:

1. Create only the files required by that milestone.
2. Add tests before or alongside behavior.
3. Keep incomplete backends behind disabled feature flags.
4. Do not weaken validation, isolation, or authentication to make a demo pass.
5. Do not put a database, remote queue, or control-plane call in the steady-state execution hot path.
6. Do not expose a capability publicly until it has a conformance test and an abuse test.
7. Do not declare a milestone complete until every exit criterion is automated.
8. Preserve generated files as generated files; never hand-edit them.
9. Use immutable digests for images, templates, guest binaries, and snapshots.
10. Treat every guest, image, command, file path, network destination, snapshot, and API parameter as hostile input.


## 0.3 Start here: the first empty-repository commit

**Assumptions.** Orion is a new Rust-first product. Linux x86-64 with KVM is the initial production execution target. Both macOS and Linux support the modeled API. Section 22.1 covers native Flash CLI and loopback HTTP on Apple Silicon. The developer-facing API is HTTP/JSON, with a typed internal RPC and bounded streaming transport. PostgreSQL and S3-compatible object storage are later production dependencies, not prerequisites for the first commit. These are design decisions, not existing code or mandatory cloud-vendor choices. Do not assume an external proprietary platform, clone a competitor's codebase, or implement a custom hypervisor. Upstream open-source runtime libraries and audited components may be integrated at pinned revisions, subject to license and security review.

### A. Initialize a new repository

Run these commands from a parent directory that does not already contain an `orion` project. If the folder already exists, inspect it locally yourself and use an additive branch; do not run a command that overwrites any file. This handbook never requires an existing repository or access to a third-party private repository.

```bash
mkdir orion
cd orion
git init -b main
# Copy the downloaded handbook here, preserving its filename.
git status --short
```

Create and commit the root governance files first. Decide the project's license with the owner; do not assign an open-source license to Orion on their behalf. Record dependencies' licenses in `THIRD_PARTY_NOTICES.md` as they are added. Do not commit credentials, KVM images, snapshots, private keys, large test outputs, or machine-specific paths.

### B. Create only the small first workspace

For the first executable PR, make a tiny `orion-control` binary and a repository task runner. The example uses Rust 2024 edition and resolver 3; select an installed stable toolchain supporting those features (Rust 1.85 or newer), verify the exact current patch version and pin it in `rust-toolchain.toml`. The commands and snippets below are implementation instructions, not a claim that Orion source has already been generated or tested.

```bash
# Run only in the new Orion root, after the initial governance commit.
mkdir -p services tools
cargo new --bin --vcs none services/orion-control
cargo new --bin --vcs none tools/xtask
```

The root `Cargo.toml` starts with:

```toml
[workspace]
resolver = "3"
members = ["services/orion-control", "tools/xtask"]

[workspace.package]
edition = "2024"

[workspace.lints.rust]
unsafe_code = "forbid"

[workspace.lints.clippy]
dbg_macro = "deny"
```

Each member explicitly inherits the workspace edition and lints in its own `Cargo.toml` (`edition.workspace = true`, `[lints] workspace = true`). Runtime/host-OS adapters that need reviewed unsafe FFI use a separately scoped exception documented in an ADR; do not weaken lint settings workspace-wide. `xtask` is initially a small CLI that dispatches `check`, `doctor` and later `generate` and `release`; its `check` command must propagate nonzero exit status and never silently install tools or change host settings. Until it exists, run the Cargo commands directly.

`rust-toolchain.toml` pins the exact selected version plus `rustfmt` and `clippy`; `Cargo.lock` is committed for reproducible application builds. `.gitignore` excludes `/target/`, local runtime state, `.env`, secret key material and build artifacts, but does not ignore `Cargo.lock` or migrations. Start with no runtime, database, TLS, Kubernetes, or cloud SDK dependency. Add libraries only when the next PR needs them.

The first executable tree is:

```text
orion/
├── ORION_GREENFIELD_IMPLEMENTATION_PLAN.md
├── README.md
├── AGENTS.md
├── ARCHITECTURE.md
├── CONTRIBUTING.md
├── SECURITY.md
├── THIRD_PARTY_NOTICES.md
├── CHANGELOG.md
├── VERSION
├── .gitignore
├── Cargo.toml
├── Cargo.lock
├── rust-toolchain.toml
├── justfile
├── docs/adr/0001-rust-monorepo.md
├── docs/development/local-development.md
├── services/orion-control/Cargo.toml
├── services/orion-control/src/main.rs
├── tools/xtask/Cargo.toml
└── tools/xtask/src/main.rs
```

The first control binary is deliberately boring: print a version, or return a typed startup error on invalid arguments. Do not pretend that a working sandbox exists. The first `justfile` exposes `fmt`, `lint`, `test`, `check`, `doctor` and `run-dev`; it invokes Cargo and `xtask` instead of implementing business logic. Every newly introduced command must be implemented and tested in the PR that documents it.

Validate from a clean checkout:

```bash
cargo metadata --locked --no-deps --format-version 1
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace
cargo run --locked -p orion-control -- --version
```

Do not use `--locked` until the first `cargo generate-lockfile` or build has generated the lockfile. Replace the generated `main.rs` with the version-handling behavior before running the last command. Do not commit placeholder success handlers or default credentials. Document any prerequisites (Rust, Git, later `just` and schema generators) and pin tools in CI; developers without KVM must still be able to run the non-hardware test suite.

### C. Add the first vertical slice before broad infrastructure

The next successive PRs add domain types, the legal state-machine reducer, runtime ports, deterministic fake backend and the minimal HTTP control handler. Do not introduce `orion-edge`, Orion Explore, Orion Light, PostgreSQL, Redis, or object storage at this stage. The first HTTP slice binds only to loopback, has an explicit development identity, and returns `202 Accepted` for create, an operation ID, stable sandbox ID and a pollable status. It never executes arbitrary user code on the host. A deterministic test runtime models the expected state, events, failures and cancellation only. The fake backend must never be deployed as an isolation mechanism.

First real-runtime target (Milestones 2–3): on one KVM Linux host, create an isolated function sandbox, run a bounded deterministic expression, retain state across two calls, explicitly reset or clone a clean warm template, and terminate without resource leaks. Measure all steps. Then add capabilities, durable persistence, routing and real production identity.

### D. Stage gates and deployment modes

| Gate | Milestones | User-visible capability | Not allowed yet |
|---|---|---|---|
| G0: bootstrap | 0 | Reproducible build, tests, documented contracts | Any sandbox service claim |
| G1: fake lifecycle | 1 | Local developer API, modeled operations and failure recovery | Arbitrary host execution, public deployment |
| G2: real isolated function | 2–3 | One-node Orion Flash function execution, measured warm-template behavior | General Linux, tenant durability unless qualified, unrestricted network |
| G3: controlled persistence | 4–7 | Policy-gated files/tools/network, qualified checkpoints, durable control state, direct routes | Public multi-tenant exposure, unsafe fallback |
| G4: developer preview | 8–12 | Published templates, explicit volume classes, Orion Explore, SDKs, experimental Orion Light | GA claims, broad anonymous exposure |
| G5: single-region production qualification | 13–14 | Multi-node, tested recovery and operational security | Unreviewed workload types or cross-region failover claims |
| G6: GA / multi-region qualification | 15 | Approved service tiers with measured SLOs and published compatibility | Unsupported snapshot migrations, arbitrary cross-region active writers |

Before G5, deploy only in an authenticated restricted engineering environment. A public endpoint is not proof of production readiness. Only enable a backend, region or capability after its **own** release gate. A failed experimental backend must not prevent shipping the qualified core.

### E. How to instruct a coding agent

Copy this short policy into `AGENTS.md` at PR 1, with the full handbook as its reference:

```text
You are implementing Orion from an empty repository.
Read ORION_GREENFIELD_IMPLEMENTATION_PLAN.md, the active milestone and applicable ADRs.
Read the current code and tests before edits; if the repository is empty, initialize only the first PR.
Implement exactly one reviewed PR/work package at a time.
Do not create unused future services, stub public endpoints as successful,
  change released contracts, enable fake or experimental runtimes in production,
  or bypass authentication, resource limits, KVM isolation or validation.
Before coding, list touched paths, existing behavior preserved and planned tests.
Write or update tests and relevant contracts with the implementation.
Run the required checks and report real results and any missing prerequisites.
A skipped hardware/security gate is not a pass. Keep the feature disabled.
Do not overwrite an unrelated file, reset a branch, force-push, delete data,
  or run a destructive database migration without explicit owner approval.
Update the implementation status and ADR only with evidence from this PR.
Stop after the active work package; report next PR and known blockers.
```

When the first PR is merged, create `docs/development/implementation-status.md` recording active milestone, last completed PR, implemented API versions, enabled capabilities per backend, hardware test availability, current pinned upstream digests, open blockers, and evidence paths. Update it in every implementation PR. This is a human-readable status record, not the source of truth for code behavior. The actual schemas, tests, migration metadata, and signed compatibility reports remain authoritative.

## 0.4 How to navigate the rest of the handbook

- Sections 1–7 establish product semantics, invariants and runtime boundaries; read before any implementation.
- Sections 8–10 are the eventual tree and ownership catalog. Create paths only when required by the active milestone.
- Sections 11–23 specify APIs, persistence, snapshots, capability brokers, networking, leases, security and development modes.
- Section 24 is the ordered build plan: each milestone has files, steps, tests and exit criteria.
- Sections 25–36 specify test/benchmark policy, compatibility, rollout, extension points and initial ADRs.
- Section 37 is the executable PR workbook: first-PR instructions, exact source-module ownership for the first vertical slice, subsequent PRs 31–62, benchmark protocol, and a feature-extension worksheet.

There are no existing Orion files to understand or protect at the beginning. The objective is to make every subsequent addition preserve the behavior already shipped. The final target is an industry-grade architecture subject to evidence and independent review, not a certification or a performance guarantee simply because the instructions were followed.

---

# 1. Product Thesis

Orion is an **agent-native compute and sandbox platform** with three execution profiles behind one stable API:

| Orion runtime | Public profile ID | Intended workloads | Implementation class |
|---|---|---|---|
| **Orion Flash** | `flash` | JavaScript, Python components, Wasm tools, short agent actions | Hardware-isolated component execution; warm-state reuse |
| **Orion Light** | `light` | Curated Python, Node.js, Go, Rust, C/C++ applications needing more POSIX behavior | Lightweight application-specific guest kernel; experimental initially |
| **Orion Explore** | `explore` | Shells, process trees, package installation, browsers, Playwright, arbitrary Linux binaries | Hardened full-Linux microVM |
| Automatic selection | `auto` | User states capabilities, not implementation | Orion selects the fastest qualified compatible profile |

The public API must describe **capabilities and semantics**, not vendor implementation details. A user should request:

```json
{
  "profile": "auto",
  "resources": {"cpu_millis": 1000, "memory_mib": 512},
  "capabilities": {
    "filesystem": true,
    "network": {"mode": "allowlist"},
    "process_tree": false,
    "browser": false,
    "snapshot": true
  }
}
```

Users can explicitly request an Orion runtime profile or let `auto` select a conforming profile. They should not need to know which underlying engine implements it.

## 1.1 Core positioning

> **Orion: agent compute that starts like a function and behaves like a computer.**

The differentiation is not merely a fast VM boot. It is a complete platform in which:

- warm sandbox restore is measured in milliseconds;
- control-plane metadata is removed from the execution hot path;
- filesystem, network, secrets, and host tools are explicit capabilities;
- persistent state is checkpointed and recoverable;
- runtimes are replaceable without breaking the public API;
- users can move from lightweight functions to full Linux only when required.

## 1.2 Why Orion must be multi-runtime

Orion Flash is designed for embedded, low-latency hardware-isolated component execution and snapshot reuse, not general-purpose full-Linux virtualization. Its capability contract covers controlled file access, network allowlisting, tool dispatch and qualified snapshot/restore. Orion Light expands compatibility for curated Linux applications through a lightweight guest kernel. Orion Explore remains the full-Linux compatibility path. All are proposed Orion profiles whose capabilities must be verified against the pinned implementation before release.

This leads to a hard architectural rule:

> **Never force one runtime to pretend it supports semantics it cannot safely or correctly provide.**

Orion must expose runtime capability discovery, maintain a conformance matrix, and use `auto` selection rather than silently degrading behavior.

## 1.3 Orion naming, engine encapsulation, and upstream use policy

### Canonical runtime naming contract

| Display name | API / configuration ID | Rust variant | Orion-owned crate |
|---|---|---|---|
| Orion Flash | `flash` | `Flash` | `orion-runtime-flash` |
| Orion Light | `light` | `Light` | `orion-runtime-light` |
| Orion Explore | `explore` | `Explore` | `orion-runtime-explore` |
| Automatic selection | `auto` | `Auto` | Not a runtime adapter |

Define the public `RuntimeProfile` enum in the domain crate at PR 4, serialized as snake_case. `Auto` is a selection policy, never an executing backend. Define internal backend identities at PR 6 (`Flash`, `Light`, `Explore`, and a development-only `Fake`); version/build digests identify engine revisions without changing public profile IDs. Keep `function`, `unikernel`, and `linux` as descriptive execution/OS terms, not public profile IDs. A greenfield v1 has no legacy aliases. Unknown profile IDs return a typed validation error.

- Apply the table consistently to API schemas and generated SDKs, CLI arguments (`--profile flash`), dashboard labels, directory paths, feature flags, configuration, template profiles, metrics, traces, snapshot compatibility metadata, logs and user-facing errors.
- Use `flash`, `light`, `explore` for stable identifiers. Example template IDs: `flash-python`, `light-node`, `explore-ubuntu`; engine version pins are implementation metadata, not product names.
- Keep engine bindings in private adapter modules (for example `src/engine/mod.rs`); use Orion-owned wrapper types and opaque handles. Where the package manager permits, alias external dependencies locally. Never expose external engine types or vendor-specific error strings through Orion public interfaces.
- A product-name lint at PR 3 shall enforce approved names across Orion-authored source, public schemas, docs, CLI help, UI and fixtures; the lint consumes a separately maintained dependency-name denylist without printing those names into product output. At PRs 7 and 12, test enum round-tripping, generated SDKs, config and CLI consistency. Never rewrite generated lockfiles, package metadata, legal notices or provenance to pass a naming lint.
- Keep actual upstream package identifiers and imports where technically required, real build pins, SBOMs, signatures, license notices, and vulnerability tracking accurate. Do not conceal upstream authorship or represent third-party code as Orion-authored. Record dependency provenance in the designated dependency and legal records only.
- Keep the separate engineering dependency reference outside the product repository; use it when qualifying the candidate engines. All dependency choices remain replaceable through the Orion adapter interface.


Orion is greenfield product code. It may consume upstream libraries and binaries, but it must not fork an entire competitor control plane.

- Pin upstream dependencies by release or commit digest.
- Record provenance in `third_party/upstreams.lock`.
- Verify signatures and checksums in CI.
- Keep all upstream-specific code inside runtime adapters.
- Never allow an upstream type to leak into Orion’s public API or domain layer.
- Review licenses before release and generate `THIRD_PARTY_NOTICES.md`.

---

# 2. Scope

## 2.1 In scope

Orion will eventually provide:

- sandbox create, inspect, list, stop, delete, hibernate, resume, clone, and snapshot;
- low-latency code and command execution;
- interactive terminal sessions with reconnect support;
- isolated filesystems and persistent named volumes;
- outbound network policy and inbound preview URLs;
- scoped secrets and host tools;
- immutable images and templates;
- Python and TypeScript SDKs first, followed by Go and Rust;
- CLI and web console;
- usage metering, quotas, audit events, and billing-grade usage records;
- multi-node scheduling and multi-region routing;
- graceful node draining and recovery;
- signed artifacts, SBOMs, vulnerability scanning, and build provenance;
- production observability and operational runbooks.

## 2.2 Explicit non-goals for the first production release

Do not delay the first stable release for these features:

- arbitrary Docker-in-Docker;
- privileged containers;
- raw host networking;
- custom kernel modules;
- GPU passthrough;
- live migration with open TCP connection preservation;
- unrestricted mounting of host paths;
- cross-region synchronous memory migration;
- shared writable root filesystems across multiple sandboxes;
- nested KVM;
- general-purpose Kubernetes replacement;
- arbitrary OCI-to-lightweight-kernel conversion without a curated compatibility gate.

These can be added later only through the extension points defined in Section 30.

---

# 3. Non-Negotiable Invariants

These invariants are more important than feature velocity.

## 3.1 Isolation invariants

1. A guest cannot directly open an arbitrary host path.
2. A guest cannot directly reach the host network namespace.
3. Network access is denied by default.
4. A sandbox cannot consume unbounded CPU, memory, process count, file descriptors, disk, output, or network bandwidth.
5. A stale node assignment cannot commit authoritative state, access a fenced durable volume, or receive new authorized data-plane traffic after its fence is superseded. Nodes fail closed on lease expiration; partitioned nodes are not assumed to know a new fence instantly. External effects cannot be undone by fencing alone.
6. A runner handling untrusted input is never the process that owns control-plane credentials.
7. Orion never intentionally serializes plaintext credentials into platform logs, debug dumps, metrics labels, or shared templates. Tenant guest memory and writable state are opaque sensitive data: after direct secret delivery, full checkpoints are blocked in v1 unless an independently qualified stronger contract is available. Revocation or a guest scrub acknowledgment alone cannot prove erasure.
8. Snapshot files are authenticated and encrypted before crossing a node trust boundary.
9. Mutable image tags are resolved to immutable digests before scheduling.
10. Debug and development isolation modes cannot be enabled in production configuration.

## 3.2 Reliability invariants

1. Mutation transport may be at-least-once, but the resulting effect must be idempotent.
2. Every state transition is validated by one state-machine implementation.
3. Desired state and observed state are separate.
4. Every asynchronous mutation produces an `Operation` resource.
5. Desired-spec generation and assignment fencing token are separate monotonic counters. Every assignment carries both; a lease renewal never advances either unless an authority transaction explicitly replaces ownership.
6. A sandbox has at most one active writer lease.
7. Control-plane recovery is driven by reconciliation, not by assuming requests complete exactly once.
8. A snapshot is either committed and verifiable or invisible; partial snapshots are never restorable.
9. A durable volume write acknowledged after an `fsync`-equivalent barrier must survive the documented failure class.
10. User-facing success is returned only after the contract’s durability and readiness conditions are true.

## 3.3 Compatibility invariants

1. Public API fields are additive within a major version.
2. Protobuf field numbers are never reused.
3. Database changes use expand/migrate/contract.
4. Snapshot, image, guest ABI, route-token, and event formats are explicitly versioned.
5. Runtime adapters implement the same mandatory base conformance suite and separate capability-specific suites; unsupported capabilities are tested as explicit rejections.
6. Experimental behavior is not enabled by `auto` unless the caller opts in.
7. Generated SDK compatibility is checked in CI.
8. Every deprecation includes a replacement, telemetry, and removal criterion.

---

# 4. Success Metrics and Engineering Targets

These are **targets to validate**, not marketing claims. A target becomes an SLO only after a repeatable benchmark and production baseline exist.

## 4.1 Latency targets

Measured on an agreed Linux/KVM reference host, with the template and snapshot resident on local NVMe and all control services healthy:

| Operation | Target p50 | Target p99 | Notes |
|---|---:|---:|---|
| Orion Flash `flash` sandbox restore inside node | ≤ 5 ms | ≤ 20 ms | Excludes WAN and user initialization not captured in template snapshot |
| Orion Flash `flash` create-to-ready, same region | ≤ 40 ms | ≤ 150 ms | Includes public edge, auth, placement, and node activation |
| Ready-sandbox exec dispatch overhead | ≤ 1 ms | ≤ 5 ms | Excludes guest work and network RTT from client |
| Local snapshot restore from warm cache | ≤ 5 ms | ≤ 25 ms | Small curated function template |
| Orion Explore restore inside node | ≤ 50 ms | ≤ 200 ms | Exact threshold must be stratified by memory and device configuration |
| Route-token verification and edge dispatch | ≤ 0.5 ms | ≤ 2 ms | No database query on cache hit |

Record separate histograms for:

- API gateway time;
- auth time;
- scheduler time;
- queue/reservation time;
- image/snapshot fetch time;
- runner acquisition time;
- backend restore time;
- guest-ready handshake time;
- exec dispatch time;
- user-code time.

Never publish one blended “startup time” that hides cold artifact downloads.

## 4.2 Reliability targets

| Area | Initial production objective |
|---|---|
| Control-plane successful request availability | 99.95% per region, excluding valid rejections |
| Exec transport for already-ready sandboxes | 99.99% per region |
| Metadata durability | No acknowledged committed control-plane mutation lost |
| Regional durable volume barrier | No acknowledged barrier lost after one node failure |
| Idempotent mutation correctness | Duplicate requests create one logical effect |
| Split-brain prevention | Zero accepted writes with stale fencing token in tests and production |
| Audit completeness | Every privileged or tenant-mutating action emits exactly one deduplicated audit record |

## 4.3 Security release target

Before multi-tenant GA:

- documented threat model reviewed by an independent security engineer;
- guest/host protocol fuzzing continuously running;
- no open critical or high-severity known vulnerability in production runtime dependencies without a written, approved exception;
- artifact signature verification enforced, not advisory;
- production nodes pass isolation self-tests at boot;
- external penetration test completed for control and data planes;
- incident response and key-compromise runbooks exercised.

---

# 5. Architecture Overview

## 5.1 Logical planes

Orion has four planes:

1. **Control plane** — identity, API, desired state, scheduling, quotas, operations, metadata, reconciliation.
2. **Data plane** — regional edge, node supervisor, isolated runners, runtime backends, exec streams, capability brokers.
3. **Artifact plane** — immutable images, guest binaries, template snapshots, sandbox snapshots, volume segments, local CAS.
4. **Telemetry and ledger plane** — metrics, traces, logs, audit records, and billing-grade usage events.

They share schemas and identity but not privileges.

```mermaid
flowchart LR
    SDK[SDK / CLI / Console] --> EDGE[Regional Orion Edge]
    SDK --> API[Orion Control API]

    API --> AUTH[Identity and Policy]
    API --> DB[(PostgreSQL)]
    API --> RECON[Reconciler]
    RECON --> SCHED[Scheduler]
    SCHED --> DIRECTORY[Sandbox Directory]
    SCHED --> NODE1[Orion Node]
    SCHED --> NODE2[Orion Node]

    EDGE --> DIRECTORYCACHE[In-memory Route Directory]
    DIRECTORYCACHE --> NODE1
    DIRECTORYCACHE --> NODE2

    NODE1 --> RUNNER1[Isolated Runner]
    NODE1 --> RUNNER2[Isolated Runner]
    RUNNER1 --> FLASH[Orion Flash]
    RUNNER2 --> EXPLORE[Orion Explore]
    RUNNER2 --> LIGHT[Orion Light]

    NODE1 --> CACHE[(Local NVMe CAS)]
    CACHE --> OBJECT[(Object Storage)]
    API --> OBJECT

    NODE1 --> LEDGER[Usage / Audit Ingest]
    API --> LEDGER
    LEDGER --> DB
    LEDGER --> OBS[OTel / Metrics / Logs]
```

## 5.2 Physical deployment evolution

Do not begin with dozens of independently deployed microservices. Keep logical boundaries in private modules or crates, then split processes only when scaling or privilege separation requires it. Begin with a single local control binary and an in-memory fake adapter; introduce node and runner as distinct processes in Milestone 2. The edge remains a logical boundary in local development until Milestone 7. PostgreSQL, object storage and distributed scheduling arrive only in their named milestones. No Kubernetes, Redis, Kafka or service mesh is required for a first working sandbox.

### Eventual deployable processes

1. `orion-control` — API, scheduler, directory authority, operations, reconciliation, quota, metadata.
2. `orion-edge` — low-latency public data-plane gateway and route-token validation.
3. `orion-node` — privileged node supervisor and local resource manager.
4. `orion-runner` — unprivileged, sandbox-scoped runtime host.
5. `orion-builder` — isolated image and template build worker.
6. `orion-maintenance` — garbage collection, compaction, consistency checks, and repair jobs.

`orion-metering` may initially run as a module in `orion-control`, but its storage contract must allow later separation. Builder and maintenance processes are introduced only when their functionality requires a separate execution identity; do not deploy all six on day one.

## 5.3 Control path versus execution path

### Create path

```text
Client
  -> control API
  -> authenticate and authorize
  -> validate spec and quota
  -> create Sandbox + Operation transactionally
  -> scheduler reserves a node
  -> node activates runtime
  -> node reports ready with matching generation/fence
  -> operation completes
  -> client receives route endpoint and short-lived route token
```

### Ready-sandbox exec path

```text
Client
  -> regional edge
  -> offline route-token verification
  -> in-memory sandbox-to-node lookup
  -> node validates generation + fence + lease
  -> runner executes
  -> multiplexed stdout/stderr/status stream
```

The ready-sandbox exec path must not synchronously call PostgreSQL, a remote policy service, or the global scheduler.

## 5.4 Failure-domain boundaries

- A control-plane process failure must not terminate running sandboxes.
- A regional edge failure must be replaceable without sandbox restart.
- A runner failure affects one sandbox by default.
- A node failure affects only sandboxes assigned to that node and must be reconciled.
- An object-store outage must not interrupt already-running sandboxes whose artifacts are locally available.
- A telemetry outage must not block user execution; bounded local buffering and shedding are required.
- A billing ledger outage may delay usage ingestion but must not lose deduplicated usage records.

---

# 6. Runtime Strategy

## 6.1 Runtime status matrix

| Backend | Initial status | Production role | Activation rule |
|---|---|---|---|
| Fake in-memory runtime | Development only | Contract testing and local control-plane development | Never enabled in production |
| Orion Flash | First production candidate | Fast functions and typed host-tool execution | `flash`, or `auto` when capability set conforms |
| Orion Light | Experimental until gates pass | Curated POSIX applications with millisecond-oriented startup | Explicit `light` opt-in only |
| Orion Explore | Production compatibility backend | Shell, arbitrary binaries, browser, process trees, broad Linux behavior | `explore`, or `auto` when stronger compatibility is required |

## 6.2 Runtime selection algorithm

The scheduler calls a pure function:

```text
select_backend(template, requested_capabilities, policy, region_capabilities)
    -> ordered list of acceptable RuntimeBackendKind
```

Hard rejection occurs when no backend can satisfy the semantic contract. Orion must not silently remove a requested capability.

Example rules:

- `browser=true` -> Orion Explore.
- `process_tree=true` and arbitrary package installation -> Orion Explore.
- Wasm component + host tools + allowlisted HTTP -> Orion Flash.
- Curated Python image with approved Light template conformance version -> Orion Light when explicitly allowed.
- `snapshot=false` does not imply a weaker isolation mode.
- A backend marked `experimental` is never selected for `auto` unless the project policy opts in.

### 6.2.1 Selection is an admission decision, not a retry mechanism

Resolve required capabilities and explicit workload kind against a published **template revision** before scheduling. A function template and a full Linux rootfs are not interchangeable binaries. `auto` may choose only between prequalified artifacts with equivalent declared semantics; if no compatible artifact exists, return `unsupported_capability` or `incompatible_template`. For an explicitly selected profile, never silently substitute another profile. A failed execution may have performed external side effects: do not retry it in Orion Explore or another runtime automatically. Do not promise live cross-runtime migration; portable data export/import is a separate operation.

## 6.3 Runtime adapter contract

All runtime backends implement one internal interface. The exact Rust syntax may evolve, but the semantic operations must remain stable:

```rust
#[async_trait::async_trait]
pub trait RuntimeBackend: Send + Sync {
    fn kind(&self) -> RuntimeBackendKind;
    fn capabilities(&self) -> RuntimeCapabilities;

    async fn prepare(&self, request: PrepareRequest) -> Result<PreparedArtifact, RuntimeError>;
    async fn create(&self, request: CreateRequest) -> Result<RuntimeInstance, RuntimeError>;
    async fn inspect(&self, instance: &RuntimeInstance) -> Result<RuntimeStatus, RuntimeError>;
    async fn exec(&self, request: ExecRequest) -> Result<ExecSession, RuntimeError>;
    async fn quiesce(&self, instance: &RuntimeInstance) -> Result<QuiesceToken, RuntimeError>;
    async fn snapshot(&self, request: SnapshotRequest) -> Result<SnapshotParts, RuntimeError>;
    async fn restore(&self, request: RestoreRequest) -> Result<RuntimeInstance, RuntimeError>;
    async fn resume(&self, instance: &RuntimeInstance) -> Result<(), RuntimeError>;
    async fn terminate(&self, instance: RuntimeInstance) -> Result<(), RuntimeError>;
}
```

Mandatory rules:

- every instance-scoped or mutating request carries validated tenant/project, sandbox ID, generation, fence, bounded deadline and cancellation context. Pure capability discovery is not instance-scoped. Use a shared `RequestContext` argument or an opaque validated session bound to that context, not optional raw strings; do not serialize process-local cancellation tokens over RPC;
- backend handles are opaque outside the adapter;
- errors are mapped to stable Orion error codes;
- no backend can write control-plane state directly;
- runtime-specific metadata is stored as a versioned opaque descriptor;
- all I/O methods have bounded deadlines. Cancellation must be classified as completed, cancelled-before-effect, or outcome-unknown; a runner watchdog can forcibly terminate a wedged runtime or host callback. A timed-out async future alone is not proof that native execution stopped;
- termination is idempotent;
- snapshot is permitted only after a successful quiesce barrier.

## 6.4 Runner process model

For untrusted multi-tenant execution, the default is **one sandbox per runner process**.

To retain low latency:

- `orion-node` keeps a pool of pre-spawned, tenant-empty runner processes;
- runners start unprivileged and join a prepared cgroup and namespace set;
- a runner receives immutable artifact file descriptors and a signed activation descriptor;
- the runner hosts exactly one tenant sandbox, then exits and is replaced;
- cross-tenant runner reuse is forbidden in the first production release;
- a same-tenant multi-sandbox runner mode may be added later only after a blast-radius ADR and benchmark.

The node supervisor must not parse arbitrary guest protocol payloads. It validates a small typed control protocol and delegates guest-facing parsing to the unprivileged runner or brokers.

---

# 7. Stable Public Product Model

## 7.1 Resource hierarchy

```text
Organization
  └── Project
       ├── API Keys / OIDC bindings
       ├── Policies
       ├── Images
       ├── Templates
       ├── Sandboxes
       │    ├── Exec Sessions
       │    ├── Snapshots
       │    ├── Port Exposures
       │    └── Volume Attachments
       ├── Volumes
       ├── Operations
       ├── Usage Records
       └── Audit Events
```

## 7.2 Identifier rules

- Use UUIDv7 for externally visible resource IDs.
- Prefix human-facing serialized IDs by type, for example `sbx_`, `snp_`, `img_`, `tpl_`, `vol_`, `op_`, `nod_`.
- Store the binary UUID separately from the presentation prefix.
- IDs are globally unique and never encode tenant secrets or node location.
- Resource names are mutable labels; IDs are identity.
- Every mutable resource has `version`, `generation`, `created_at`, `updated_at`, and optional `deleted_at`.

## 7.3 Desired and observed state

The user changes desired state. Reconcilers update observed state.

```json
{
  "metadata": {
    "id": "sbx_...",
    "generation": 12,
    "resource_version": 41
  },
  "spec": {
    "desired_state": "running"
  },
  "status": {
    "observed_generation": 12,
    "phase": "ready",
    "conditions": []
  }
}
```

This avoids treating a synchronous API handler as the authority on whether distributed work succeeded.

## 7.4 Sandbox phases

```mermaid
stateDiagram-v2
    [*] --> Pending
    Pending --> Placing
    Placing --> Starting
    Starting --> Ready
    Ready --> Busy
    Busy --> Ready
    Ready --> Hibernating
    Hibernating --> Hibernated
    Hibernated --> Resuming
    Resuming --> Ready
    Ready --> Stopping
    Busy --> Stopping
    Hibernated --> Stopping
    Stopping --> Stopped
    Stopped --> Starting
    Pending --> Failed
    Placing --> Failed
    Starting --> Failed
    Resuming --> Failed
    Ready --> Failed
    Failed --> Starting: retryable repair
    Failed --> Deleting
    Stopped --> Deleting
    Hibernated --> Deleting
    Deleting --> Deleted
    Deleted --> [*]
```

A transition is accepted only when:

- the desired generation is current;
- the actor owns the current lease or is the control-plane reconciler;
- the fencing token matches;
- the transition appears in the central transition table;
- all required preconditions and resource reservations exist.

## 7.5 Operation resources

Every asynchronous mutation returns an operation:

```json
{
  "id": "op_...",
  "kind": "sandbox.create",
  "resource_id": "sbx_...",
  "state": "running",
  "progress": 0.4,
  "retryable": true,
  "error": null
}
```

Operation properties:

- an operation has one stable idempotency scope;
- retry attempts append events but do not create another logical operation;
- terminal states are `succeeded`, `failed`, or `cancelled`;
- clients may poll or subscribe;
- operation retention is configurable but audit linkage is permanent;
- cancellation is best-effort and reports whether the irreversible point was crossed.

---

# 8. Repository Structure

This is the **target tree after all phases**, not the first commit. Create the repository incrementally. Empty directories, speculative crates, schemas for features not yet implemented, and unnecessary process splits must not be added ahead of their milestone. A target crate may remain a private module until its boundary has a real caller or security requirement. The bootstrap tree in Section 0.3 is authoritative for the first commit.

```text
.
├── AGENTS.md
├── ARCHITECTURE.md
├── CHANGELOG.md
├── CONTRIBUTING.md
├── Cargo.lock
├── Cargo.toml
├── LICENSE
├── ORION_GREENFIELD_IMPLEMENTATION_PLAN.md
├── README.md
├── SECURITY.md
├── THIRD_PARTY_NOTICES.md
├── VERSION
├── clippy.toml
├── deny.toml
├── justfile
├── rust-toolchain.toml
├── rustfmt.toml
├── .cargo/
│   └── config.toml
├── .config/
│   └── nextest.toml
├── .github/
│   ├── CODEOWNERS
│   ├── dependabot.yml
│   ├── pull_request_template.md
│   └── workflows/
│       ├── pr.yml
│       ├── api-compat.yml
│       ├── kvm-integration.yml
│       ├── security.yml
│       ├── benchmark.yml
│       └── release.yml
├── api/
│   ├── buf.yaml
│   ├── buf.gen.yaml
│   ├── buf.lock
│   ├── openapi/
│   │   └── orion-control-v1.yaml
│   └── proto/orion/v1/
│       ├── common.proto
│       ├── error.proto
│       ├── operation.proto
│       ├── sandbox.proto
│       ├── exec.proto
│       ├── image.proto
│       ├── template.proto
│       ├── snapshot.proto
│       ├── volume.proto
│       ├── node.proto
│       ├── routing.proto
│       ├── policy.proto
│       ├── usage.proto
│       └── audit.proto
├── crates/
│   ├── orion-domain/
│   ├── orion-application/
│   ├── orion-api-types/
│   ├── orion-config/
│   ├── orion-crypto/
│   ├── orion-errors/
│   ├── orion-eventing/
│   ├── orion-identity/
│   ├── orion-policy/
│   ├── orion-protocol/
│   ├── orion-state-machine/
│   ├── orion-store/
│   ├── orion-placement/
│   ├── orion-artifacts/
│   ├── orion-cas/
│   ├── orion-image/
│   ├── orion-snapshot/
│   ├── orion-volume/
│   ├── orion-runtime-api/
│   ├── orion-runtime-fake/
│   ├── orion-runtime-flash/
│   ├── orion-runtime-explore/
│   ├── orion-runtime-light/
│   ├── orion-fs-broker/
│   ├── orion-net-broker/
│   ├── orion-secret-broker/
│   ├── orion-exec/
│   ├── orion-metering/
│   ├── orion-telemetry/
│   └── orion-testkit/
├── services/
│   ├── orion-control/
│   ├── orion-edge/
│   ├── orion-node/
│   ├── orion-runner/
│   ├── orion-builder/
│   └── orion-maintenance/
├── guests/
│   ├── abi/
│   ├── flash-component/
│   ├── light/
│   └── linux-agent/
├── sdk/
│   ├── typescript/
│   ├── python/
│   ├── go/
│   └── rust/
├── cli/
│   └── orion/
├── web/
│   └── console/
├── migrations/
│   ├── control/
│   └── ledger/
├── deploy/
│   ├── local/
│   ├── systemd/
│   ├── helm/
│   ├── terraform/
│   ├── images/
│   └── policies/
├── docs/
│   ├── adr/
│   ├── architecture/
│   ├── api/
│   ├── compatibility/
│   ├── security/
│   ├── operations/
│   ├── benchmarks/
│   └── development/
├── tests/
│   ├── conformance/
│   ├── contract/
│   ├── integration/
│   ├── e2e/
│   ├── chaos/
│   ├── security/
│   ├── compatibility/
│   └── performance/
├── tools/
│   ├── xtask/
│   ├── benchmark/
│   ├── image-inspector/
│   ├── snapshot-inspector/
│   ├── protocol-fuzzer/
│   └── release/
└── third_party/
    ├── upstreams.lock
    ├── checksums/
    ├── licenses/
    └── patches/
```

---

# 9. Dependency and Ownership Rules

## 9.1 Layering

```text
API adapters / binaries
        ↓
application use cases
        ↓
domain + state machine + ports
        ↓
infrastructure adapters
```

Allowed dependencies:

- `orion-domain` depends only on small foundational crates and standard serialization/time/ID abstractions.
- `orion-state-machine` depends on `orion-domain`, not on databases or runtimes.
- `orion-application` depends on domain ports and orchestrates use cases.
- infrastructure crates implement ports; they do not define business policy.
- services assemble dependencies and own process lifecycle.
- runtime adapters depend on `orion-runtime-api`; `orion-runtime-api` cannot depend on any backend.
- brokers cannot import the control service.
- generated API types are translated at service boundaries; they are not the domain model.

Forbidden dependencies:

- domain -> SQLx;
- domain -> Axum/Tonic;
- control API -> Orion Flash or Orion Explore directly;
- runtime adapter -> PostgreSQL;
- guest ABI -> cloud SDK;
- metrics -> billing decisions;
- web console -> database;
- one service importing another service’s private modules.

## 9.2 Standard crate layout

Every library crate should use this shape unless an ADR justifies another:

```text
crate-name/
├── Cargo.toml
├── README.md
└── src/
    ├── lib.rs
    ├── error.rs
    ├── model.rs
    ├── ports.rs
    ├── service.rs
    └── tests.rs
```

Rules:

- `lib.rs` re-exports the deliberate public surface only.
- `model.rs` contains crate-owned types, not database row types.
- `ports.rs` contains traits required from external systems.
- `service.rs` contains pure orchestration or implementation logic.
- `error.rs` maps internal failure categories without leaking secret material.
- large crates split by bounded context, not by generic names such as `utils.rs`.
- avoid `common`, `helpers`, and `misc`; put behavior with its owner.

## 9.3 Standard service layout

```text
service-name/
├── Cargo.toml
├── README.md
└── src/
    ├── main.rs
    ├── bootstrap.rs
    ├── config.rs
    ├── health.rs
    ├── shutdown.rs
    ├── transport/
    └── wiring/
```

`main.rs` must remain small. It loads configuration, initializes telemetry, calls bootstrap, and handles shutdown. Business behavior belongs in crates.


# 10. File-by-File Responsibility Catalog

This section defines what belongs in each proposed path and, equally important, what must not be placed there.

## 10.1 Root files

### `README.md`

Keep this user-facing and concise:

- what Orion is;
- supported development modes;
- prerequisites;
- five-minute fake-runtime quick start;
- Linux/KVM quick start link;
- links to architecture, security, API, and contribution docs.

Do not turn the README into the internal architecture specification. Link to this plan and `ARCHITECTURE.md`.

### `ARCHITECTURE.md`

A current, concise description of the implemented architecture—not aspirational architecture. It must include:

- deployed processes;
- control and data paths;
- persistence systems;
- runtime status matrix;
- trust boundaries;
- links to ADRs.

Update it in the same pull request that changes a major boundary.

### `AGENTS.md`

Instructions for human and AI coding agents:

- read this implementation plan and relevant ADRs;
- identify the active milestone;
- do not edit generated code;
- do not bypass tests or security controls;
- run required commands before proposing completion;
- list changed invariants in the pull request;
- do not implement unrelated future milestones;
- stop and write an ADR when a public contract or boundary must change.

### `CONTRIBUTING.md`

Define:

- development setup;
- branch and pull-request process;
- commit convention;
- testing tiers;
- generated-code workflow;
- security reporting link;
- benchmark submission rules;
- dependency addition checklist.

### `SECURITY.md`

Contain only the public security policy:

- supported versions;
- private reporting channel;
- expected disclosure process;
- response classifications;
- statement that public issues must not contain exploit details.

The threat model belongs in `docs/security/`.

### `CHANGELOG.md`

Use a structured changelog. Include public API, behavior, security, snapshot-format, and migration changes. Internal refactors with no user impact need not be listed.

### `VERSION`

Single source for the Orion product version used by release automation. Runtime and snapshot format versions remain separate constants.

### `Cargo.toml`

Workspace membership, shared dependency versions, release profiles, lints, and feature policy. Centralize versions to prevent hidden drift.

Required release profile principles:

- overflow checks according to risk review;
- panic strategy chosen explicitly per binary;
- symbols retained in controlled debug artifacts, not necessarily production binaries;
- link-time optimization evaluated by benchmarks, not assumed;
- no backend enabled by default solely because it compiles.

### `Cargo.lock`

Committed. Release artifacts must be produced from the exact lockfile.

### `rust-toolchain.toml`

Pin the stable Rust toolchain and required components. Upgrade through a dedicated pull request with full KVM, fuzz-smoke, and benchmark validation.

### `deny.toml`

Configure:

- license allowlist;
- duplicate dependency policy;
- denied crates;
- advisory database handling;
- source restrictions.

Any advisory ignore requires owner, reason, expiry date, and compensating control.

### `justfile`

The stable developer command surface. Required recipes:

```text
just bootstrap
just generate
just fmt
just lint
just check
just test-unit
just test-contract
just test-integration
just test-kvm
just test-security-smoke
just benchmark-smoke
just dev-fake
just dev-kvm
just migrate
just verify-generated
just release-check
```

Recipes call scripts or `xtask`; they must not duplicate complex logic.

### `THIRD_PARTY_NOTICES.md`

Generated or verified during release. List runtime dependencies, distributed binaries, guest components, licenses, source locations, and modifications.

## 10.2 API files

### `api/openapi/orion-control-v1.yaml`

The public HTTP control-plane contract. It owns:

- resource CRUD;
- asynchronous operations;
- pagination;
- idempotency headers;
- error envelope;
- auth scopes;
- request/response examples.

Do not include internal node control RPCs.

### `api/proto/orion/v1/common.proto`

Shared protocol primitives:

- typed IDs;
- timestamps and durations;
- resource metadata;
- labels;
- conditions;
- pagination;
- generation and fencing values.

### `error.proto`

Stable machine-readable errors and structured detail messages. Never encode a Rust error string as the contract.

### `operation.proto`

Operation resource, progress events, cancellation request, terminal result, and retry metadata.

### `sandbox.proto`

Sandbox spec, status, desired state, phase, capabilities, resources, template reference, runtime profile, and lifecycle mutations.

### `exec.proto`

Multiplexed execution protocol, including stdin, stdout, stderr, exit status, resize, signal, heartbeat, resume cursor, flow control, and terminal metadata.

### `image.proto`

Image source, immutable digest, architecture, media type, build status, SBOM/provenance references, and compatibility metadata.

### `template.proto`

Template manifest, runtime profile, guest ABI, image digest, warm-snapshot reference, default resources, and policy constraints.

### `snapshot.proto`

Snapshot resource and manifest references. Blob layout remains internal, but version and compatibility metadata are public where users need migration visibility.

### `volume.proto`

Volume class, size, durability mode, attachment mode, generation, mount target, barrier semantics, and status.

### `node.proto`

Internal node registration, heartbeat, capabilities, cache inventory summaries, reservations, drain state, and activation commands.

### `routing.proto`

Internal directory updates and public route-token claims. Keep private signing details out of generated public SDKs.

### `policy.proto`

Typed capability policies. Avoid arbitrary unvalidated JSON policy blobs in the first implementation.

### `usage.proto`

Billing-grade usage event schema with integer quantities, units, start/end times, event identity, and correction linkage.

### `audit.proto`

Actor, action, resource, decision, result, source, request ID, and policy version. Secret values and command output are prohibited.

### `api/buf.yaml`, `buf.gen.yaml`, and `buf.lock`

Own linting, dependency locking, code generation, and breaking-change checks. CI must compare against the last released API baseline.

## 10.3 Foundational crates

### `crates/orion-domain`

Canonical domain entities and value objects. No SQL, HTTP, gRPC, runtime, or cloud SDK dependencies.

Owns:

- organizations and projects;
- sandbox spec/status;
- image, template, snapshot, and volume metadata;
- operation and condition models;
- resource versions and generations;
- capability and resource requests.

### `crates/orion-application`

Use cases and orchestration:

- create sandbox;
- request state change;
- issue exec authorization;
- reconcile desired state;
- build template;
- create snapshot;
- attach volume;
- expose port.

It depends on abstract ports for persistence, scheduling, runtimes, artifacts, policies, and events.

### `crates/orion-api-types`

Generated public/internal API code plus explicit translation modules. Generated source goes under `src/generated/`; handwritten translation code goes elsewhere. Never add domain behavior to generated messages.

### `crates/orion-errors`

Stable internal categories and conversion rules:

- invalid argument;
- unauthenticated;
- permission denied;
- not found;
- conflict;
- precondition failed;
- resource exhausted;
- deadline exceeded;
- unavailable;
- data loss;
- internal.

Errors carry a safe public message and an internal causal chain. The safe message must be reviewed for data leakage.

### `crates/orion-config`

Typed configuration loading and validation. Configuration precedence:

```text
compiled safe defaults
  < configuration file
  < environment variables
  < explicit CLI development overrides
```

Production must reject unknown keys and insecure combinations.

### `crates/orion-crypto`

Cryptographic envelopes, digest types, route-token signing/verification abstractions, artifact encryption metadata, key identifiers, and key-rotation interfaces. Do not implement custom cryptographic primitives.

### `crates/orion-identity`

API key verification, OIDC principal mapping, service identity integration, and auth context. Store only keyed digests of high-entropy API keys; display plaintext once.

### `crates/orion-policy`

Typed authorization and capability decisions. It compiles project policy into a versioned policy bundle suitable for offline node enforcement.

### `crates/orion-protocol`

Framing, version negotiation, checksums, bounded decoding, backpressure, and request correlation for node-runner and guest-host communication.

### `crates/orion-state-machine`

The only legal sandbox, operation, snapshot, volume-attachment, and node-drain transition tables. Include property tests proving illegal transitions remain illegal.

### `crates/orion-eventing`

Event publisher/consumer interfaces, transactional outbox implementation, deduplication, and optional future transport adapters. PostgreSQL outbox is first; a message broker can be introduced later without changing domain behavior.

### `crates/orion-store`

PostgreSQL repositories, transactions, query models, row-to-domain translation, advisory-lock usage if any, and migration compatibility checks. A repository method must always require tenant/project scope where applicable.

### `crates/orion-placement`

Pure scheduling filters, scores, capacity accounting, reservations, fairness, and explainability. Database and network calls remain adapters outside the scoring core.

### `crates/orion-telemetry`

OpenTelemetry initialization, trace propagation, structured logging conventions, metric instruments, redaction, and cardinality enforcement.

### `crates/orion-testkit`

Deterministic clocks, fake ID generators, in-memory stores, fake runtime, test certificates, protocol helpers, model-based state-machine harnesses, and failure injection. Production crates must not depend on it.

## 10.4 Artifact and persistence crates

### `crates/orion-artifacts`

Artifact descriptor, object-store interface, upload/download verification, signed-envelope metadata, lifecycle states, and garbage-collection references.

### `crates/orion-cas`

Local content-addressed cache:

- immutable blob admission;
- hash verification;
- atomic rename;
- reference pins;
- lease-aware eviction;
- size accounting;
- corruption quarantine;
- startup scrub.

### `crates/orion-image`

OCI ingestion, Orion image manifests, root filesystem conversion, architecture checks, immutable tag resolution, and image compatibility metadata.

### `crates/orion-snapshot`

Snapshot manifest, quiesce orchestration, chunk descriptors, encryption envelope, commit protocol, restore validation, clone semantics, and snapshot compatibility.

### `crates/orion-volume`

Named-volume metadata, attachment leases, single-writer fencing, journaling, flush barriers, recovery, compaction, and durability classes.

## 10.5 Runtime crates

### `crates/orion-runtime-api`

Runtime traits, normalized capabilities, opaque handles, lifecycle request/response types, and conformance hooks. It contains no backend code.

### `crates/orion-runtime-fake`

Deterministic fake backend for unit, contract, and local development. It must simulate failures, timeouts, capacity exhaustion, stale fences, and partial progress. It is compile-time excluded from production binaries.

### `crates/orion-runtime-flash`

Flash adapter integration:

- guest/template loading;
- VM creation;
- snapshot/restore;
- host-function registration;
- cancellation;
- output capture;
- memory limits;
- backend health self-test;
- Flash engine version compatibility.

It must not implement project authorization or directly open tenant host paths.

### `crates/orion-runtime-light`

Light adapter, curated kernel/initrd manifest, guest-ready handshake, POSIX compatibility reporting, snapshot behavior, and version pinning. Keep disabled by default until its release gate passes.

### `crates/orion-runtime-explore`

Explore engine process lifecycle, jailer invocation, API client, kernel/rootfs configuration, vsock guest-agent transport, network namespace binding, snapshot operations, CPU compatibility, and cleanup.

## 10.6 Capability and execution crates

### `crates/orion-fs-broker`

Host-mediated filesystem service with descriptor-relative path resolution, quotas, atomic writes, directory operations, metadata operations, and snapshot barriers.

### `crates/orion-net-broker`

DNS resolution, egress policy, private-address blocking, connection proxying, rate limits, byte accounting, and inbound-port registration. No raw socket pass-through for the lightweight profiles.

### `crates/orion-secret-broker`

Secret-reference resolution, host-mediated credential operations, short-lived material delivery, exposure tracking, redaction registration, lease expiry, revocation, and snapshot blocking.

### `crates/orion-exec`

Exec-session lifecycle, stream multiplexing, bounded buffering, terminal resize, signal handling, reconnect cursors, cancellation, and exit semantics.

### `crates/orion-metering`

Usage event construction, monotonic counters, deduplication keys, corrections, aggregation boundaries, and integer unit conversions. Metrics are not used as the billing ledger.

## 10.7 Services

### `services/orion-control`

Owns public control API, auth middleware, policy evaluation, idempotency, operations, scheduling coordination, desired-state writes, directory authority, reconciliation, and administrative health endpoints.

It does not execute guest code.

### `services/orion-edge`

Owns public data-plane connections:

- route-token verification;
- regional routing cache;
- node connection pooling;
- exec stream proxying;
- preview URL ingress;
- rate limiting;
- connection draining.

No control-plane database query on the normal ready-sandbox path.

### `services/orion-node`

Small privileged supervisor:

- host self-test;
- capacity inventory;
- runner pool;
- cgroup and namespace creation;
- local CAS;
- artifact fetch;
- activation fencing;
- node heartbeat;
- drain and shutdown;
- orphan cleanup.

It must not possess customer API keys or broad object-store write credentials.

### `services/orion-runner`

Unprivileged sandbox process:

- receives one activation descriptor;
- initializes one runtime backend;
- connects only to approved brokers;
- serves node-local exec and lifecycle commands;
- exits after sandbox termination.

### `services/orion-builder`

Runs hermetic image/template builds in an isolated backend. Produces immutable artifacts, SBOM, provenance, signatures, vulnerability report, and compatibility results.

### `services/orion-maintenance`

Performs mark-and-sweep garbage collection, cache scrub, snapshot verification, volume compaction, orphan repair, database consistency checks, and retention enforcement. Every destructive action supports dry-run and bounded batches.

## 10.8 Guest directories

### `guests/abi`

Versioned guest-host ABI schemas and generated bindings. ABI compatibility is independent from public API compatibility.

### `guests/flash-component`

Curated Wasm/component guest packages for JavaScript and Python-oriented function execution. Keep the guest surface minimal and capability-driven.

### `guests/light`

Pinned lightweight guest-kernel configurations, kernel build manifests, compatibility tests, runtime-specific patches, and curated language images. Do not store mutable downloaded toolchains in Git.

### `guests/explore-agent`

Minimal Rust or static guest agent for Orion Explore. Responsibilities:

- ready handshake;
- exec and terminal protocol;
- signals;
- process supervision;
- mount/volume preparation;
- quiesce hooks;
- health reporting;
- resume notification.

It must not contain cloud credentials.

## 10.9 SDK, CLI, and console

### `sdk/typescript`

First public SDK. Generated types plus handwritten ergonomic client, retries, idempotency, operation waiter, exec stream, and browser-safe APIs.

### `sdk/python`

First public SDK. Sync and async clients, operation waiter, file transfer, exec streaming, typed errors, and retry policy.

### `sdk/go` and `sdk/rust`

Added after the v1 contract stabilizes. Generated code alone is not considered a supported SDK.

### `cli/orion`

Thin client over the public SDK. It must never call private node APIs. Required commands eventually include:

```text
orion auth
orion sandbox create|get|list|delete|hibernate|resume|clone
orion exec
orion shell
orion cp
orion snapshot create|list|restore
orion image build|push|inspect
orion template create|inspect
orion volume create|attach|detach
orion port expose
orion operation wait
orion doctor
```

### `web/console`

Uses only public or explicitly documented console APIs. It must not become a second implementation of authorization or state transitions.

## 10.10 Deployment and documentation

### `deploy/local`

Local PostgreSQL, object-store emulator, development identity, fake runtime, and optional Linux/KVM profile. Development credentials must be unmistakably non-production.

### `deploy/systemd`

Hardened bare-metal unit files for node, edge, and runner supervisor components. Include capability bounding, filesystem protection, restart policy, and limits.

### `deploy/helm`

Control-plane and edge charts. Do not deploy KVM nodes through Helm until the operational model is explicitly validated.

### `deploy/terraform`

Network, database, object storage, KMS, load balancers, service identities, and node groups. Modules must expose safe defaults and prevent public node management ports.

### `deploy/images`

Reproducible host and guest image build definitions. No hand-built production images.

### `docs/adr`

Immutable numbered decisions. Supersede old ADRs rather than rewriting history.

### `docs/compatibility`

Runtime capability and application compatibility matrices generated from conformance results.

### `docs/security`

Threat model, trust boundaries, hardening guide, key hierarchy, vulnerability handling, secure development lifecycle, and penetration-test remediation summaries.

### `docs/operations`

Runbooks for every alert and destructive operation.

### `docs/benchmarks`

Hardware descriptions, benchmark methodology, raw result links, regression thresholds, and interpretation rules.

---

# 11. Public API Design

## 11.1 HTTP control-plane endpoints

Initial v1 resource surface:

```text
POST   /v1/projects/{project_id}/sandboxes
GET    /v1/projects/{project_id}/sandboxes/{sandbox_id}
GET    /v1/projects/{project_id}/sandboxes
PATCH  /v1/projects/{project_id}/sandboxes/{sandbox_id}
DELETE /v1/projects/{project_id}/sandboxes/{sandbox_id}

POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:hibernate
POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:resume
POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:clone
POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:snapshot
POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:issueRouteToken

POST   /v1/projects/{project_id}/images:build
GET    /v1/projects/{project_id}/images/{image_id}
GET    /v1/projects/{project_id}/images

POST   /v1/projects/{project_id}/templates
GET    /v1/projects/{project_id}/templates/{template_id}
GET    /v1/projects/{project_id}/templates

POST   /v1/projects/{project_id}/volumes
GET    /v1/projects/{project_id}/volumes/{volume_id}
POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:attachVolume
POST   /v1/projects/{project_id}/sandboxes/{sandbox_id}:detachVolume

GET    /v1/projects/{project_id}/operations/{operation_id}
POST   /v1/projects/{project_id}/operations/{operation_id}:cancel
GET    /v1/projects/{project_id}/operations/{operation_id}/events
```

Execution and high-volume file transfer should use the data-plane streaming protocol, not large JSON bodies.

## 11.2 Mutation headers

Every externally retryable mutation supports:

```text
Authorization: Bearer ...
Idempotency-Key: caller-generated-high-entropy-value
If-Match: resource-version-or-etag   # where updating an existing resource
X-Orion-Request-ID: optional caller request id
```

Rules:

- idempotency is scoped by tenant, principal, method, normalized route, and key;
- reuse with a different request hash returns `409 idempotency_key_reused`;
- successful and deterministic client-error responses may be replayed;
- transient server failures are not permanently cached;
- the server generates a request ID if absent;
- `If-Match` prevents lost updates;
- clients must not retry non-idempotent interactive exec creation unless they provide an explicit `exec_id`.

## 11.3 Error envelope

```json
{
  "error": {
    "code": "sandbox_not_ready",
    "message": "The sandbox is not ready for execution.",
    "retryable": true,
    "request_id": "req_...",
    "details": [
      {
        "type": "condition",
        "phase": "resuming",
        "retry_after_ms": 25
      }
    ]
  }
}
```

Requirements:

- `code` is stable and documented;
- `message` is safe for users;
- internal stack traces remain in protected logs;
- retryability is explicit;
- `Retry-After` is used when meaningful;
- validation details point to fields without reflecting secret values.

## 11.4 Pagination

Use opaque, signed or authenticated page tokens. Tokens include query shape, sort key, tenant scope, and expiry. Do not expose database offsets for high-cardinality resources.

## 11.5 Route token

A short-lived signed route token allows offline edge verification. Claims include:

```json
{
  "iss": "orion-control",
  "aud": "orion-data-plane",
  "sub": "principal-or-session-id",
  "project_id": "prj_...",
  "sandbox_id": "sbx_...",
  "generation": 12,
  "fencing_token": 94,
  "policy_digest": "sha256:...",
  "allowed_actions": ["exec", "files.read", "files.write"],
  "region": "us-west",
  "exp": 1788300000,
  "jti": "rtk_..."
}
```

Rules:

- short lifetime;
- audience-bound;
- key ID and rotation support;
- edge verifies signature locally;
- node verifies generation and fence;
- a reassignment invalidates an old token at authorities that have observed the new fence; the old node also stops admitting work and executing when its local lease expires;
- tokens are never accepted for control-plane mutations;
- user policy changes may force policy-digest rotation and route revocation. Define a maximum revocation propagation window; validate bounded cache age, short token expiry, and local lease validity; push urgent revocations and fail closed when the relevant policy or lease cannot be safely refreshed. Never advertise instantaneous revocation across a network partition.

## 11.6 Exec streaming protocol

Exec is a bidirectional framed stream. Frames have:

```text
protocol_version
exec_id
stream_id
sequence
ack_sequence
frame_type
payload_length
payload
checksum or authenticated transport protection
```

Frame types:

- `start`;
- `stdin`;
- `stdout`;
- `stderr`;
- `terminal_resize`;
- `signal`;
- `status`;
- `exit`;
- `heartbeat`;
- `window_update`;
- `error`;
- `close`.

Protocol rules:

1. Maximum frame size is bounded.
2. Every buffer has a configured upper bound.
3. Slow readers cause backpressure or controlled termination, never node OOM.
4. Stdout and stderr retain independent ordering.
5. Exit is terminal and includes code, signal, reason, timestamps, and resource usage.
6. Interactive reconnect uses `exec_id`, a resume token, and last acknowledged sequence.
7. Resume buffers are bounded by bytes and time.
8. Signals are capability-checked.
9. Command and environment limits are validated before runner activation.
10. Sensitive environment variables are redacted from audit and debug output.

---

# 12. Domain Model

## 12.1 `SandboxSpec`

Minimum fields:

```text
profile
runtime_constraints
image_or_template_ref
entrypoint
arguments
environment_secret_refs
environment_plain_values
resource_limits
capability_policy
network_policy
volume_mounts
idle_policy
snapshot_policy
region_policy
labels
metadata_annotations
```

Plain environment values are allowed only under size limits and are treated as potentially sensitive user data. Do not include them in platform logs. Warn in SDKs about dedicated secret references; do not infer or transform secret-looking values. Treat free-form values and guest files as opaque data when handling checkpoints.

## 12.2 `SandboxStatus`

```text
phase
observed_generation
assigned_region
assigned_node
runtime_backend
runtime_version
guest_abi_version
fencing_token
conditions
route_revision
ready_at
last_activity_at
hibernated_at
failure_summary
resource_usage_summary
```

Do not return raw host paths, internal IP topology, object-store keys, or secret material.

## 12.3 Conditions

Conditions use stable types:

```text
Scheduled
ArtifactsReady
RunnerReady
GuestReady
NetworkReady
VolumesReady
Ready
Degraded
SnapshotBlocked
QuotaLimited
Draining
Recovering
```

Each condition contains status, reason code, safe message, transition timestamp, and observed generation.

## 12.4 Template model

A template is immutable after publication and references:

- exact runtime profile;
- runtime adapter compatibility range;
- architecture;
- immutable guest/kernel/rootfs/image digests;
- guest ABI version;
- base snapshot digest if present;
- default capabilities and maximum allowed capabilities;
- default and maximum resources;
- build provenance;
- SBOM and vulnerability policy result;
- compatibility test result digest;
- publication and deprecation state.

Create a new template revision rather than mutating a published one.

## 12.5 Snapshot types

1. **Template snapshot** — sanitized, cloneable, contains no tenant data, can be cached broadly.
2. **Sandbox checkpoint** — tenant-scoped, encrypted, preserves one sandbox lineage.
3. **Debug snapshot** — explicit restricted feature, short retention, additional approval and audit.

Template snapshots and tenant checkpoints must never share authorization rules merely because their blob format is similar.

## 12.6 Volume modes

```text
ephemeral     # deleted with sandbox
local         # survives runner restart; may not survive node loss
regional      # barrier survives a node failure
read_only     # attachable to many sandboxes
single_writer # exactly one active fencing lease
```

Do not claim multi-writer POSIX semantics until a real distributed consistency design exists.

---

# 13. Database and Consistency Design

## 13.1 PostgreSQL is the metadata authority

Use PostgreSQL for control metadata, operations, leases, idempotency records, outbox events, audit index, and usage ledger index. Object bytes do not belong in PostgreSQL.

Initial tables:

```text
organizations
projects
principals
api_keys
project_bindings
policies
images
image_builds
templates
sandboxes
sandbox_operations
sandbox_events
sandbox_assignments
sandbox_leases
snapshots
volumes
volume_attachments
nodes
node_heartbeats
node_reservations
idempotency_records
outbox_events
usage_events
usage_corrections
audit_events
retention_pins
```

## 13.2 Important sandbox columns

```text
id UUID PRIMARY KEY
tenant_id UUID NOT NULL
project_id UUID NOT NULL
name TEXT NULL
spec JSONB NOT NULL
status JSONB NOT NULL
desired_state SMALLINT NOT NULL
phase SMALLINT NOT NULL
generation BIGINT NOT NULL
observed_generation BIGINT NOT NULL
resource_version BIGINT NOT NULL
fencing_token BIGINT NOT NULL
assigned_region TEXT NULL
assigned_node_id UUID NULL
runtime_profile SMALLINT NOT NULL
runtime_backend SMALLINT NULL
template_digest BYTEA NOT NULL
created_at TIMESTAMPTZ NOT NULL
updated_at TIMESTAMPTZ NOT NULL
deleted_at TIMESTAMPTZ NULL
```

Use typed columns for fields involved in filtering, uniqueness, state transitions, leases, and scheduling. JSONB is for evolvable spec/status detail, not as a substitute for database design.

## 13.3 Transactional create

One transaction must:

1. validate idempotency record or reserve key;
2. insert sandbox with generation `1` and phase `Pending`;
3. insert operation;
4. insert audit event or audit outbox item;
5. insert reconciliation outbox event;
6. finalize idempotency response reference.

The runtime is not called inside this transaction.

## 13.4 Leases and fencing

A sandbox assignment includes:

```text
sandbox_id
node_id
lease_id
lease_expiry
fencing_token
assignment_generation
```

When ownership changes, increment the fencing token transactionally. Every mutating node/runner command includes the token. The node and persistent-volume layer reject lower tokens even when the old process is still alive.

Lease renewal uses database server time or a carefully defined authority, not unsynchronized node wall clocks.

A fence is effective only at a resource authority that enforces it. A node checking its own stale token is not sufficient. Issue short bounded execution leases with a conservative local monotonic expiry (accounting for round-trip time and clock uncertainty). Stop new work and terminate/quiesce affected instances before the local deadline if renewal fails. The control plane may issue a new writer only after the old writer is provably stopped, its lease plus safety margin has expired, or its protected storage authority rejects the old fence. Shared durable volume commit checks the fence atomically with its manifest/segment update. For a partition, prefer temporary unavailability to two active writers. Arbitrary external HTTP side effects remain non-transactional; expose `outcome_unknown` and require user-level idempotency rather than claim exactly-once execution.

## 13.5 Transactional outbox

Domain state and outbox event are committed in one PostgreSQL transaction. A dispatcher publishes events at least once. Consumers deduplicate by event ID and aggregate version.

Do not use `LISTEN/NOTIFY` as the durable queue. It may be used as a wake-up signal while the table remains authoritative.

## 13.6 Reconciliation

Reconcilers select resources whose desired and observed states differ or whose conditions are stale. They:

- acquire a short reconciliation lease;
- re-read current resource version;
- compute the next legal action;
- execute one bounded side effect;
- persist observation or retry status;
- release or renew lease.

Every action is safe to repeat after timeout.

## 13.7 Database migration policy

Use expand/migrate/contract:

1. add nullable/new schema;
2. deploy code that writes both forms if required;
3. backfill in bounded resumable batches;
4. deploy code that reads the new form;
5. verify telemetry and consistency;
6. remove old reads/writes;
7. enforce constraints;
8. remove old columns in a later release.

Never combine an irreversible destructive migration with the first code deployment that depends on it.

---

# 14. Artifact Plane

## 14.1 Immutable content addressing

All artifacts are identified by digest:

```text
sha256:<hex>
```

Artifacts include:

- OCI manifests and layers;
- normalized Orion images;
- guest binaries;
- kernels and initrds;
- template snapshots;
- checkpoint memory chunks;
- volume segments;
- SBOMs;
- provenance attestations;
- compatibility reports;
- policy bundles.

Mutable names resolve to digests before activation.

## 14.2 Object-store layout

The object key is an implementation detail, but a safe conceptual layout is:

```text
orion/{environment}/blobs/sha256/{first-two}/{digest}
orion/{environment}/manifests/images/{digest}
orion/{environment}/manifests/templates/{digest}
orion/{environment}/manifests/snapshots/{tenant-scope}/{snapshot-id}
orion/{environment}/volumes/{tenant-scope}/{volume-id}/segments/{sequence}
orion/{environment}/attestations/{subject-digest}/{attestation-digest}
```

Authorization must not rely solely on obscurity of object keys.

## 14.3 Local CAS admission

1. Fetch to a randomized temporary path.
2. Enforce maximum expected size.
3. Stream through digest verification.
4. Validate media type and manifest.
5. Verify signature/provenance policy.
6. `fsync` file and containing directory when durability requires it.
7. Atomically rename to digest path.
8. Mark admitted in local metadata.
9. Pin while any sandbox, runner, operation, or transfer references it.

Corrupt content is quarantined and never retried in a tight loop.

## 14.4 Eviction

Eviction considers:

- active reference pins;
- warm-template priority;
- recent and predicted use;
- artifact fetch cost;
- tenant fairness;
- minimum free-space watermark;
- emergency high watermark.

Never evict a file while a runner only holds its path name. Pass an open file descriptor or maintain a strong pin.

---

# 15. Snapshot and Restore Design

## 15.1 Snapshot manifest

The manifest must include at least:

```text
snapshot_format_version
snapshot_id
snapshot_type
tenant_scope
sandbox_id and lineage where applicable
sandbox_generation
fencing_token_at_capture
runtime_backend
runtime_backend_version
guest_abi_version
template_digest
architecture
cpu_compatibility_domain
memory_artifact descriptors
filesystem artifact descriptors
volume barrier positions
network resume policy
secret exposure classification and policy evidence
policy_digest
created_at
creator service identity
encryption metadata
integrity digests
signature envelope
```

## 15.2 Safe-point protocol

Snapshot is allowed only when:

- no guest-host call is in flight;
- exec sessions have reached a defined quiesce state or snapshot policy allows termination;
- filesystem broker has flushed metadata and data to the requested durability boundary;
- named volumes have recorded barrier positions;
- secret broker confirms no raw-secret exposure has tainted this guest lineage, and no active non-snapshotable credential or capability remains;
- network broker records that connections will be invalidated or explicitly restorable;
- runtime reports a consistent CPU and memory state.

If a safe point cannot be reached before the deadline, snapshot fails without publishing partial state.

## 15.3 Two-phase snapshot commit

1. Mark snapshot resource `Creating`.
2. Quiesce sandbox and obtain a one-use quiesce token.
3. Produce temporary memory, runtime-state, filesystem, and volume references.
4. Hash and encrypt each artifact.
5. Upload artifacts under temporary or digest keys.
6. Construct manifest.
7. Verify every referenced artifact by size and digest.
8. Sign or authenticate the manifest envelope.
9. Transactionally mark snapshot `Ready` and add retention pins.
10. Resume or hibernate the sandbox according to the request.
11. Clean temporary artifacts asynchronously.

A manifest is never marked `Ready` before all dependencies are verifiable.

## 15.4 Encryption

- Generate a unique data-encryption key per snapshot or artifact group.
- Encrypt data with an approved AEAD mode.
- Wrap the data key through KMS/HSM-managed keys.
- Record key ID, algorithm, nonce information, and wrapped key in the manifest.
- Bind tenant ID, snapshot ID, format version, and artifact digest as authenticated associated data.
- Support key rotation by rewrapping data keys without rewriting all blobs where possible.
- Never reuse a nonce with the same data key.

## 15.5 Restore validation

Before mapping or executing restored state:

1. authenticate caller and tenant scope;
2. verify manifest signature/envelope;
3. verify every digest and size;
4. check snapshot-format compatibility;
5. check runtime and guest ABI compatibility;
6. check host architecture and CPU compatibility domain;
7. check template and policy digest;
8. confirm secret exposure classification and checkpoint eligibility under current policy;
9. reserve resources and acquire a new fencing token;
10. restore with new instance nonce and regenerated ephemeral identity;
11. issue guest resume/clone event;
12. run readiness probes before advertising `Ready`.

## 15.6 Clone semantics

Cloning a snapshot must regenerate:

- sandbox ID;
- instance nonce;
- runtime session IDs;
- guest random state;
- temporary credentials;
- route token;
- hostname and machine identity where exposed;
- monotonic-time base metadata as required.

External TCP connections are not promised to survive cloning or resume. The guest must receive a resume event and reconnect. The underlying full-Linux engine does not guarantee guest network connectivity after snapshot resume; Orion’s contract must make reconnect behavior explicit rather than hide it.

## 15.7 Snapshot compatibility policy

Backend capability flags must separately describe process-local rewind, cross-instance template cloning, durable serialization, and durable restore after runner/node restart. A backend exposing an in-memory snapshot object does not automatically support durable checkpoint serialization. In Milestone 3, use only the proved in-memory or local immutable template contract. Milestone 5 requires verified durable round-trip support from the pinned runtime. If unsupported, keep tenant hibernate disabled for that backend; never simulate preservation by rerunning user code. Orion Explore snapshots depend on compatible CPU feature exposure, devices, kernel/rootfs state, and runtime versions. Cross-backend restore is unsupported. Flash engine snapshots also have no blanket cross-version compatibility guarantee.


- A runtime release declares readable and writable snapshot format ranges.
- Writers use the newest format approved for the deployment wave.
- Readers support at least the current and previous supported production format when feasible.
- Snapshot migration occurs through an offline verified converter, never by mutating bytes in place.
- Golden snapshots are tested on every runtime upgrade.
- A rollback plan must account for snapshots created by the newer version.

---

# 16. Filesystem and Volume Design

## 16.1 Filesystem layers

```text
read-only base image or template
          +
private writable sandbox overlay
          +
zero or more named volume mounts
          +
explicit ephemeral tmpfs
```

Base content is shared by digest. Writable state is tenant-specific.

## 16.2 Lightweight-runtime filesystem broker

For Orion Flash and Orion Light host-mediated access:

- pre-open allowed root directories;
- resolve all operations relative to directory file descriptors;
- reject absolute path escape, `..` escape, magic links, and unsafe symlink traversal;
- use kernel-supported descriptor-relative resolution such as `openat2` constraints where available;
- never trust string canonicalization alone;
- enforce per-operation byte, path-length, file-count, and time limits;
- normalize error mapping without revealing host paths;
- account read/write bytes for quota and metering;
- serialize conflicting metadata updates where POSIX semantics require it.

Supported v1 operations should include:

```text
open/read/write/close
stat/lstat
mkdir/rmdir
rename
unlink
truncate
fsync/fdatasync
read directory
readlink with policy
chmod subset if needed
atomic create and replace
```

Unsupported operations return explicit capability errors; they must not silently succeed.

## 16.3 Orion Explore filesystem

Initial safe approach:

- immutable read-only root image;
- a private writable workspace block device;
- optional writable root image created through filesystem reflink/copy-on-write support on approved host filesystems;
- Orion Explore guest agent mounts and reports readiness;
- no arbitrary host-directory mount;
- volume files are opened and passed within the Orion Explore jail;
- snapshot and disk consistency are coordinated.

Avoid depending on a device mode whose snapshot support is incomplete. Validate every Orion Explore device combination against the exact supported release.

## 16.4 Volume barrier semantics

For `regional` volumes:

- normal writes may be buffered according to documented semantics;
- `fsync`, explicit Orion flush, snapshot, hibernate, and detach create a durability barrier;
- success means all prior writes are committed to the regional durable log/object set and manifest pointer;
- each barrier receives a monotonically increasing sequence;
- recovery replays only complete authenticated segments;
- single-writer lease and fencing token are checked on every segment commit.

## 16.5 Volume attachment rules

- `read_only` volumes may attach broadly according to policy.
- `single_writer` volumes have one writer lease.
- attach and detach are operations.
- forced detach increments fencing before new attach.
- a stale writer may continue running but cannot commit data.
- mount target collisions are rejected before activation.
- snapshots record volume barrier positions, not uncontrolled copies of live volume internals.

---

# 17. Network Design

## 17.1 Default deny

Every sandbox starts with no network access unless its policy grants it. Policies distinguish:

- DNS;
- outbound TCP;
- outbound UDP where supported;
- HTTP method/host/path constraints where using an HTTP proxy;
- inbound exposed ports;
- service-to-service private endpoints;
- bandwidth and connection limits.

## 17.2 Egress broker

The broker must defend against:

- loopback and host-service access;
- link-local metadata services;
- RFC1918/private network access unless explicitly permitted;
- IPv6 private/local ranges;
- DNS rebinding;
- decimal/hex/octal IP representations;
- redirects to blocked destinations;
- hostname/SNI mismatch;
- excessive DNS answers;
- connection floods;
- slowloris behavior;
- unbounded response bodies.

For hostname allowlists:

1. normalize and validate hostname;
2. resolve through controlled DNS;
3. filter every returned address;
4. bind the approved address set to the connection attempt;
5. re-evaluate redirects;
6. log policy decision without recording sensitive payload.

## 17.3 Orion Explore networking

Use a sandbox-specific network namespace, TAP device, and controlled host routing. Enforce egress through policy-aware NAT/proxy. The node supervisor prepares the namespace; the Orion Explore process receives only the assigned interface.

## 17.4 Inbound preview URLs

- sandbox never binds directly to a public host address;
- user registers a guest port through Orion;
- edge creates a signed exposure record;
- URL maps to sandbox ID, generation, and port;
- edge performs auth according to exposure mode;
- idle timeout, body size, header size, and connection count are bounded;
- generation change invalidates old exposure routes;
- private previews require authenticated principals;
- public previews require explicit opt-in and abuse controls.

## 17.5 Resume behavior

Network connections are treated as ephemeral. On restore:

- old sockets are invalid;
- guest receives a `resume` event;
- DNS and credentials are reacquired;
- inbound route is rebound only after readiness;
- clients retry according to application semantics.

---

# 18. Secret Design

## 18.1 Secret references, not values

Sandbox specs contain references:

```json
{
  "name": "DATABASE_URL",
  "secret_ref": "sec_...",
  "version": "latest-at-activation"
}
```

Control metadata never stores plaintext secret values.

## 18.2 Delivery modes

Preferred order:

1. host-mediated credential operation or proxy;
2. short-lived, narrowly scoped credential delivered through an authorized file or message, only with explicit snapshot restriction;
3. ephemeral file mount with strict permissions and a documented checkpoint prohibition for the tainted lineage;
4. environment variable only for necessary compatibility, with the same direct-exposure restrictions.

## 18.3 Snapshot interaction

Once arbitrary guest code can read raw credential bytes, mark the sandbox lineage `SecretExposed` **irreversibly for that lineage** in v1. Such a guest can copy a secret into process memory, files, child processes, swap or output. Unmounting, expiration, revocation and even a cooperative scrub hook do not establish that all copies are gone. Keep full-memory and writable-state checkpoints/clones disabled for these lineages. Only clean re-creation from a verified secret-free template clears the exposure classification; user-selected exported data remains tenant-sensitive and never becomes a shared template automatically.

Prefer host-mediated tools and credentialed proxy calls where the credential itself never crosses into the guest. Treat tool results as potentially sensitive user data; scope each call by authorization and deadline. Template snapshots must be produced before any tenant or secret binding. For ordinary permitted tenant checkpoints, enforce tenant encryption, strict access controls and short retention; do not promise that arbitrary user input can be scanned to prove absence of secrets. Redact platform-generated errors, and disable core dumps. A future opt-in secret-bearing checkpoint tier requires its own threat model, key policy, revocation semantics, retention and explicit user-facing contract; it is not part of v1.

## 18.4 Redaction

Secret broker registers exact secret byte patterns and derived presentation forms with bounded redactors for user-visible logs. Redaction is defense-in-depth, not permission to log secrets.

---

# 19. Scheduling and Node Management

## 19.1 Node capability advertisement

Each node reports:

```text
architecture
kernel version
KVM availability
runtime backend versions
CPU compatibility domain
NUMA topology
allocatable CPU/memory/storage
local artifact cache summary
network class
confidential-compute capability if any
drain state
health checks
security baseline version
```

Node claims are authenticated and periodically revalidated by local self-tests.

## 19.2 Hard placement filters

Reject nodes that do not satisfy:

- requested region or data residency;
- architecture;
- runtime/backend support;
- guest ABI and snapshot compatibility;
- CPU compatibility domain;
- required memory/CPU/storage;
- network capability;
- volume locality/attachment constraints;
- project security policy;
- node health and drain state;
- artifact size versus disk pressure;
- tenant isolation class.

## 19.3 Scoring

Score remaining nodes using:

- warm template snapshot present;
- image layers present;
- free runner available;
- expected activation latency;
- memory and CPU headroom;
- cache pressure;
- tenant fairness;
- failure-domain spread;
- volume locality;
- current error rate;
- node thermal or throttling indicators where available.

Scheduling decisions must emit an explanation for debugging and tuning.

## 19.4 Reservations

Placement creates a time-bounded reservation before activation. Node admission verifies:

- reservation ID;
- sandbox generation;
- fencing token;
- resource quantities;
- expiry;
- signed control-plane identity.

Resources are released on expiry, failed activation, or terminal cleanup.

## 19.5 Node drain

Drain modes:

- `cordon` — no new placements;
- `graceful` — hibernate or stop eligible sandboxes, let pinned workloads finish;
- `urgent` — checkpoint where possible, fence assignments, terminate by deadline;
- `security` — immediately revoke node trust, rotate credentials, fence all assignments.

Every mode has a runbook and audit event.

## 19.6 Node loss

On missed heartbeat:

1. mark node `Suspect` after a short threshold;
2. stop new routes and placements;
3. verify through independent health path;
4. mark `Lost` only after configured evidence;
5. increment fencing tokens for recoverable sandboxes;
6. restore from latest committed checkpoint or report data-loss boundary honestly;
7. quarantine potentially stale volume writers;
8. retain diagnostics according to security policy.

Never allow both old and new node assignments to commit volume writes.

---

# 20. Security Architecture

## 20.1 Trust boundaries

```text
Internet client
  | public TLS + user identity boundary
Regional edge
  | service identity + signed route token boundary
Node supervisor
  | local privileged control boundary
Runner process
  | process / namespace / cgroup boundary
Hardware-isolated guest
  | guest-host capability ABI boundary
Filesystem / network / secret brokers
  | explicit capability boundary
Artifact store and KMS
  | encrypted artifact boundary
```

## 20.2 Node privilege separation

`orion-node` may need narrow privilege for namespaces, cgroups, TAP devices, and runner creation. Minimize it:

- separate privileged setup from unprivileged steady-state work;
- drop capabilities immediately after use where possible;
- use a dedicated service account;
- mount a minimal read-only filesystem view;
- deny arbitrary outbound network;
- do not load user images in the privileged process;
- do not parse guest filesystem metadata in the privileged process;
- keep KMS and object-store permissions scoped to needed operations;
- run runners under unique UIDs or isolated identity strategy;
- apply seccomp, namespaces, cgroup v2, `no_new_privs`, and Landlock/LSM controls where supported.

## 20.3 Orion Flash defense-in-depth

Orion Flash provides hardware-backed isolation, but Orion still wraps each tenant sandbox in an unprivileged runner process because:

- VMM and host-function bugs are part of the threat model;
- capability brokers parse hostile requests;
- process isolation narrows blast radius;
- cgroups account host-side runtime cost;
- runner termination provides deterministic cleanup.

## 20.4 Orion Explore defense-in-depth

- launch the production Explore engine only through its jailer or an equivalently reviewed isolation layer;
- keep default seccomp filters enabled;
- one Explore engine process per microVM;
- use cgroup v2 resource limits;
- use a dedicated network namespace;
- minimize devices;
- pin supported releases and apply security patches;
- secure snapshot files outside Orion Explore because the underlying Explore engine treats host/API/snapshot inputs as trusted and does not provide full artifact lifecycle security;
- never use debug or experimental builds as production binaries.

## 20.5 Threat-to-control matrix

| Threat | Primary controls |
|---|---|
| Guest escapes VMM | Hardware virtualization, minimal guest surface, patched runtime, runner isolation, seccomp, LSM, no host credentials |
| Path traversal/symlink escape | Pre-opened roots, descriptor-relative resolution, `openat2` constraints, fuzzing, no raw host paths |
| SSRF/metadata theft | Default deny, controlled DNS, private-range blocks, redirect revalidation, no host namespace |
| Snapshot poisoning | Signature, AEAD, digest verification, schema limits, compatibility checks, tenant binding |
| Cross-tenant snapshot data | Separate authorization, per-tenant encryption, process lifecycle, memory cleanup, clone reseed |
| Stale writer/split brain | Monotonic fencing token checked by node and volume commit path |
| Resource exhaustion | cgroup v2, quotas, bounded protocol frames, rate limits, output caps, deadlines |
| Secret leakage | Reference model, short-lived delivery, snapshot blocking, log redaction, no dumps |
| Supply-chain compromise | Pinned inputs, isolated builds, SBOM, signatures, provenance, admission verification |
| Control-plane credential theft | Short-lived workload identity, scoped roles, KMS, rotation, audit, no credentials in runners |
| Malicious image | Isolated builder, image scanning, no privileged mode, runtime policy, immutable digest |
| Side channels | Isolation classes, CPU scheduling policy, no shared writable memory across tenants, future confidential-compute tier |

## 20.6 Service identity

Use mutually authenticated workload identity. SPIFFE/SPIRE is a suitable standards-based implementation path. Service identities should look conceptually like:

```text
spiffe://orion.example/control/orion-control
spiffe://orion.example/region/us-west/orion-edge
spiffe://orion.example/region/us-west/node/nod_...
spiffe://orion.example/region/us-west/builder/bld_...
```

Node bootstrap requires attestation or a narrowly scoped enrollment flow. Static shared service secrets are prohibited.

## 20.7 Key hierarchy

Separate keys for:

- public API/session signing;
- route-token signing;
- artifact manifest signing;
- per-environment KMS wrapping;
- audit integrity;
- node enrollment;
- development-only local signing.

Rotation must support overlapping verification windows and explicit compromise revocation.

## 20.8 Security tests

Required automated adversarial cases:

- path traversal through `..`, symlink races, hard links, magic links, Unicode, and path length;
- DNS rebinding and redirect chains;
- metadata-service IP variants;
- oversized and malformed protocol frames;
- decompression bombs;
- malicious snapshot manifests and integer overflows;
- stale fence replay;
- idempotency key collision/reuse;
- API authorization matrix;
- secret leakage into logs, snapshots, crash dumps, and telemetry;
- fork bombs and output floods;
- guest crash and hostile shutdown timing;
- object-store corruption;
- builder producing unexpected mutable artifacts.

---

# 21. Observability, Audit, and Metering

## 21.1 Telemetry standards

Use OpenTelemetry for trace, metric, and log correlation. Propagate trace context across:

```text
client -> edge/control -> scheduler -> node -> runner -> broker
```

Do not propagate untrusted trace baggage blindly into internal services.

## 21.2 Metrics

Required metric families include:

```text
orion_api_request_duration_seconds
orion_api_request_total
orion_operation_duration_seconds
orion_scheduler_decision_duration_seconds
orion_scheduler_rejection_total
orion_node_allocatable_cpu_millis
orion_node_allocatable_memory_bytes
orion_node_runner_pool_available
orion_sandbox_activation_duration_seconds
orion_runtime_create_duration_seconds
orion_runtime_restore_duration_seconds
orion_exec_dispatch_duration_seconds
orion_exec_active
orion_snapshot_create_duration_seconds
orion_snapshot_restore_duration_seconds
orion_snapshot_cache_hit_total
orion_artifact_fetch_bytes_total
orion_cas_corruption_total
orion_volume_barrier_duration_seconds
orion_network_connections_active
orion_network_egress_bytes_total
orion_fencing_rejection_total
orion_protocol_decode_error_total
orion_usage_event_backlog
orion_audit_event_failure_total
```

Cardinality rules:

- never use sandbox ID, exec ID, request ID, user ID, full hostname, URL, or error string as metric labels;
- region, backend, operation kind, result category, and bounded reason code are acceptable;
- high-cardinality identifiers belong in traces or structured logs with access controls.

## 21.3 Structured logs

Every platform log includes:

```text
timestamp
severity
service
version
region
node_id when relevant
request_id
trace_id
operation_id when relevant
safe event code
bounded structured fields
```

Command output is user data and goes to a separate user-log channel, not platform operational logs.

## 21.4 Audit events

Audit events record:

- authenticated actor and service identity;
- tenant/project;
- action;
- resource type and ID;
- policy decision and policy digest;
- request ID and source metadata;
- result category;
- old/new generation for mutations;
- timestamp;
- privileged override reason if used.

Audit events are append-only. Corrections append a new event; they do not rewrite history.

## 21.5 Usage ledger

Billable usage uses integer units:

- CPU nanoseconds;
- memory byte-seconds;
- local and durable storage byte-seconds;
- network egress bytes;
- snapshot bytes retained;
- build CPU/memory consumption;
- optional active sandbox duration.

Each event has a globally unique ID and deterministic deduplication identity. Corrections reference previous events. Never bill directly from Prometheus counters.

## 21.6 Telemetry failure policy

- metrics drop before user traffic fails;
- logs use bounded disk buffers;
- audit and usage events use durable local spooling with quotas;
- once critical spool limits are reached, privileged mutations may fail closed while ordinary exec traffic follows documented policy;
- no unbounded queue is allowed.


# 22. Development Environments

## 22.1 Supported modes

### Mode A — fake runtime

Works on macOS and Linux. Runs:

- `orion-control`;
- PostgreSQL or in-memory store depending on milestone;
- local object-store emulator;
- fake node and fake runtime;
- SDK/CLI tests.

Use for API, state machine, UI, operations, policy, and failure-injection work.

### Mode B — Linux/KVM single node

Runs the real node/runner and Orion Flash and Orion Explore integrations on a supported Linux host with `/dev/kvm` access. Keep this target for Linux runtime qualification, isolation, durable recovery and performance work. A developer using a Mac can run these tests in the isolated Linux workflow.

### Mode C — multi-node integration environment

At least three KVM nodes, real PostgreSQL HA configuration or representative managed service, object storage, KMS test environment, regional edge replicas, and fault injection. Required before multi-tenant production release.

### Mode D — native Apple Silicon Flash development

Use the [Mac instructions](docs/compatibility/flash-apple.md) with a physical
Apple Silicon Mac, ARM64 Python 3.11+, Xcode tools and rustup. Start with
`just setup-mac` and `just doctor-mac`. Use `just test-mac` for the full local
suite and `just benchmark-mac` for real VM measurements. The separate
`just dev-mac` command starts the modeled API from Mode A. Use
`just flash-mac-build` to verify the pinned image and sign the host,
`just flash-mac` for hardware acceptance and `just flash-mac-run PATH ARG`
for a local Wasm fixture. Use `just flash-mac-serve` with
[explicit credentials](docs/compatibility/flash-apple.md#4-run-the-native-loopback-http-api)
for loopback execution. Verify it with `just test-mac-http`.
Each invocation uses one disposable host process
per guest, in-memory state and a bounded input channel. It grants no service
credentials, shared directories or network access to the guest. The Linux
service in Mode B remains the target for broker and persistence work.

## 22.2 Bootstrap behavior

`just bootstrap` must:

1. verify Rust toolchain;
2. verify required generators and build tools;
3. install only repository-local or explicitly approved tools;
4. verify generated-code versions;
5. create development configuration from a safe example;
6. start or explain local dependencies;
7. run a smoke test;
8. never silently change host security settings.

`orion doctor` or `just doctor` must report:

- OS and architecture;
- KVM access;
- cgroup v2 availability;
- required kernel capabilities;
- filesystem reflink/sparse-file support;
- available disk space;
- runtime backend versions;
- object-store and database connectivity;
- clock synchronization status;
- warnings that block production mode.

## 22.3 Configuration naming

Use nested environment variables:

```text
ORION__ENVIRONMENT=development
ORION__CONTROL__DATABASE_URL=...
ORION__CONTROL__LISTEN_ADDR=127.0.0.1:8080
ORION__EDGE__LISTEN_ADDR=127.0.0.1:8443
ORION__NODE__ID=nod_...
ORION__NODE__RUNNER_POOL_SIZE=8
ORION__ARTIFACTS__ENDPOINT=...
ORION__TELEMETRY__OTLP_ENDPOINT=...
```

Secrets should be provided by secret manager/file descriptor integration, not committed `.env` files. A `.env.example` may contain only fake values.

---

# 23. Milestone Execution Rules

Each milestone below is a **release gate**, not merely a task list.

For every milestone:

- create an issue or project item for each numbered step;
- implement in small pull requests that keep `main` releasable;
- add or update ADRs before merging architectural divergence;
- keep feature flags off by default until the exit gate passes;
- publish benchmark and conformance artifacts from CI;
- document rollback before production canary;
- do not begin the next runtime capability merely because the happy path demo works.

A milestone is complete only when:

```text
code + tests + docs + security behavior + observability + rollback
```

are all present.

---

# 24. Phase-by-Phase Implementation Plan

## Milestone 0 — Repository Foundation and Guardrails

**Progress** · Bootstrap, local checks, governance files, CI and the development manifest are implemented. Protected main and license selection remain open.

### Goal

Create a reproducible Rust monorepo with architecture governance, generated-code discipline, baseline telemetry, and CI. No real guest execution yet.

### Files to create

```text
Cargo.toml
Cargo.lock
rust-toolchain.toml
rustfmt.toml
clippy.toml
deny.toml
justfile
README.md
ARCHITECTURE.md
AGENTS.md
CONTRIBUTING.md
SECURITY.md
CHANGELOG.md
VERSION
THIRD_PARTY_NOTICES.md
.cargo/config.toml
.config/nextest.toml
.github/CODEOWNERS
.github/pull_request_template.md
.github/workflows/pr.yml
.github/workflows/api-compat.yml
tools/xtask/
docs/adr/0001-rust-monorepo.md
docs/adr/0002-control-data-plane-separation.md
docs/adr/0003-pluggable-runtime-contract.md
docs/adr/0004-desired-observed-state.md
docs/adr/0005-capability-based-host-access.md
docs/development/local-development.md
```

### Steps

1. Initialize the Cargo workspace with no backend-specific default features.
2. Add workspace lint configuration: warnings denied in CI, unsafe code policy explicit, missing-doc policy for public crates.
3. Implement `tools/xtask` commands for generation, checks, and release validation.
4. Add a minimal `orion-config`, `orion-errors`, and `orion-telemetry` crate only if needed by the bootstrap binary.
5. Add structured logging with a request/trace ID even for the smoke service.
6. Add dependency policy, license checks, vulnerability checks, secret scanning, and generated-file drift checks.
7. Add pull-request template fields:
   - active milestone;
   - changed contracts;
   - threat-model impact;
   - migration/rollback;
   - tests and benchmark impact.
8. Add a merge gate that requires formatting, lint, unit tests, docs, dependency policy, and no generated drift.
9. Define release artifact naming and target architectures without yet publishing production images.
10. Make `just check` the one local command matching required PR validation.

### Tests and checks

- clean checkout can run `just bootstrap` and `just check`;
- dependency and license scan passes;
- intentionally changed generated fixture causes CI failure;
- config rejects unknown production keys;
- logs contain service/version/trace fields and no ANSI in JSON mode.

### Exit criteria

- all root contracts exist;
- `main` is protected by automated checks;
- ADR process is documented;
- no runtime dependency has leaked into foundational crates;
- repository produces an unsigned development build manifest with source revision and checksums; once a dedicated development signing key exists, test signing and verification. No development signature is trusted by production.

### Do not do yet

- no PostgreSQL schema;
- no Kubernetes deployment;
- no Orion Flash or Orion Explore integration;
- no public API claim;
- no web console.

---

## Milestone 1 — Domain, State Machines, API Contracts, and Fake Runtime

**Progress** · The modeled lifecycle is working. Run `just check` and `just production-check`. V1 is a local development contract.

### Goal

Establish the stable Orion model and prove the complete lifecycle against deterministic in-memory adapters before introducing KVM or distributed systems.

### Files to create

```text
api/openapi/orion-control-v1.yaml
api/buf.yaml
api/buf.gen.yaml
api/proto/orion/v1/common.proto
api/proto/orion/v1/error.proto
api/proto/orion/v1/operation.proto
api/proto/orion/v1/sandbox.proto
api/proto/orion/v1/exec.proto
crates/orion-domain/
crates/orion-state-machine/
crates/orion-runtime-api/
crates/orion-runtime-fake/
crates/orion-api-types/
crates/orion-application/
crates/orion-testkit/
services/orion-control/
tests/contract/
tests/conformance/runtime/
docs/api/lifecycle.md
docs/adr/0006-api-versioning.md
docs/adr/0007-idempotent-operations.md
```

### Steps

1. Define IDs, metadata, labels, generations, resource versions, conditions, and timestamps.
2. Define `SandboxSpec`, `SandboxStatus`, runtime profiles, resource limits, and capability requests.
3. Implement the desired/observed state model.
4. Implement legal transition tables as pure functions.
5. Property-test that arbitrary event sequences cannot reach an illegal state.
6. Define `Operation` and operation events.
7. Define normalized runtime interface and capability matrix.
8. Implement a fake runtime with controllable delays and injected failures.
9. Implement in-memory repositories and outbox interfaces.
10. Implement create/get/list/delete/hibernate/resume flows against the fake backend.
11. Implement idempotency request hashing and conflict behavior.
12. Generate API types; write explicit API-domain translation.
13. Add an in-process or local HTTP control service for contract tests.
14. Add golden API fixtures and error examples.
15. Add a runtime conformance harness that every future backend must execute.

### Required state-machine tests

- duplicate create request returns one sandbox and one logical operation;
- stale resource version cannot update desired state;
- illegal transition is rejected;
- retry after timeout converges;
- failed activation can retry without duplicate resources;
- deletion wins over delayed ready callback;
- stale generation observation is ignored;
- cancellation before and after irreversible point is differentiated;
- terminal operation cannot return to running;
- list pagination is stable under concurrent insertions.

### Runtime conformance v0

Every production backend must pass the mandatory base suite, and must pass each advertised capability suite. A fake backend covers the modeled capabilities, not hardware behavior. In the following list, checkpoint/restore, signal and process-like behavior apply only when advertised:

```text
create -> ready
exec -> ordered output + exit
cancel -> bounded termination
hibernate -> hibernated
restore -> ready
terminate twice -> success/idempotent
inspect unknown -> not found
stale fence -> rejected
resource limit -> normalized error
backend crash -> normalized unavailable/failure observation
```

### Exit criteria

- public v1 resource model is reviewable;
- API breaking-change check is active;
- all lifecycle behavior works through fake adapters;
- domain and state-machine crates have no network/database/runtime dependencies;
- fake runtime cannot compile into a production feature set.

### Rollback rule

Because no external production users exist, schema corrections are allowed only through reviewed API changes. Never begin real backend work while lifecycle semantics remain ambiguous.

---

## Milestone 2 — Node/Runner Boundary and Host Isolation Skeleton

**Complete for the fixed Linux fixture · December 28, 2026.** The
[qualification run](https://github.com/tanzil7890/orion/actions/runs/52266108869/job/161631422679)
used an ephemeral GitHub-hosted x86-64 VM. This closes packages 11–12
for the milestone's modeled workload. Production admission remains disabled.

- [x] Steps 1–3. Both peers validate bounded messages, sequence, identity, runtime, resource profile, fixture manifest and policy digests. The broker list is empty.
- [x] Steps 4–7. The node checks host readiness and the live service identity and quotas. The service manager creates isolated slots before assigning any lease. Separate UIDs, seccomp, AppArmor, private namespaces, a minimal root and hard limits are enforced.
- [x] Steps 8–9. The runner executes the built-in fixture. The node rejects replay and stale mutations. The runner independently checks the lease and enforces a monotonic hard stop.
- [x] Steps 10–12. Each slot exits after one assignment. The node verifies removal before clearing ownership. Restart recovery checks the recorded process identity and cgroup. Control values are separate from service diagnostics.
- [x] Failure suite. The job tests resource exhaustion, an incorrect CPU profile, malformed traffic, node and runner death during activation, stop during execution with a live descendant, expiry with a paused supervisor and successful restart.
- [x] Cleanup. Ten two-slot cycles verify 20 activations, zero leftover cgroups, sockets or records, plus process, namespace and mount checks during forced failures.

See [host controls and limits](docs/security/node-hardening.md) and
[the service decision](docs/adr/0008-one-sandbox-per-runner.md). The
KVM device check runs separately from the fixture, which has no VM device.

### Goal

Create the actual local data-plane process boundary using the fake runtime. Prove privilege separation, fencing, resource accounting, and cleanup before adding a real VMM.

### Files to create

```text
api/proto/orion/v1/node.proto
api/proto/orion/v1/routing.proto
crates/orion-protocol/
services/orion-node/
services/orion-runner/
deploy/systemd/orion-node.service
deploy/systemd/orion-runner@.service
deploy/local/node-config.toml
tests/integration/node-runner/
tests/security/runner-isolation/
docs/architecture/node-runner.md
docs/security/node-hardening.md
docs/adr/0008-one-sandbox-per-runner.md
```

### Steps

1. Define a versioned node-runner control protocol over Unix domain sockets.
2. Add bounded framing, deadlines, correlation IDs, and protocol negotiation.
3. Implement activation descriptor containing sandbox ID, generation, fence, runtime kind, resource limits, artifact descriptors, policy digest, and broker endpoints.
4. Build `orion-node` host self-test:
   - cgroup v2;
   - namespaces;
   - KVM access when enabled;
   - filesystem capabilities;
   - disk watermarks;
   - clock health.
5. Build a pre-spawned runner pool containing no tenant data.
6. On activation, move runner into a sandbox cgroup and namespaces before handing it user descriptors.
7. Drop privileges and apply `no_new_privs`, seccomp baseline, rlimits, and LSM policy where available.
8. Run the fake runtime inside the runner.
9. Validate generation and fence on every mutating command.
10. Implement deterministic teardown:
    - stop accepting commands;
    - terminate runtime;
    - close broker channels;
    - kill descendants;
    - release mounts/network namespace;
    - remove cgroup after empty;
    - delete temporary state;
    - exit runner.
11. Add orphan scanner after node restart.
12. Add runner stdout/stderr separation from guest output.

### Failure tests

- kill node while runner lives;
- kill runner during activation;
- send malformed length prefix and oversized frame;
- replay activation with stale fence;
- exhaust file descriptors;
- fork child processes and terminate runner;
- fill temporary disk;
- send shutdown concurrently with exec;
- node restart discovers and safely handles orphan state;
- runner cannot read node credential/config paths.

### Exit criteria

- one sandbox activation works through an isolated runner;
- stale-fence commands are rejected at node and runner;
- runner cleanup leaves no process, mount, namespace, or cgroup leak in repeated tests;
- node process stays healthy after hostile runner protocol traffic;
- privilege and filesystem tests prove runner cannot access protected host resources.

### Do not do yet

- no real internet egress;
- no secrets;
- no durable snapshots;
- no multi-node scheduler.

---

## Milestone 3 — Orion Flash Function Runtime Vertical Slice

**Complete for the G2 development scope · December 28, 2026.**
The [hardware job](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662237005) exercises the authenticated loopback API,
the node supervisor and two single-use KVM services on a disposable Linux VM.
[Repository checks](https://github.com/tanzil7890/orion/actions/runs/52275386794) and [the original isolation suite](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662236542)
cover rollback and compatibility. See the [Flash API guide](docs/compatibility/flash-function.md)
and [runtime decision](docs/adr/0010-flash-qualification.md).

- [x] Package 13. Verify SDK release 0.20.0, source, license, archive checksums, complete dependency locks and the guest ELF. Refuse missing KVM or an incompatible version. Retest the model.
- [x] Package 14. Implement create, inspect, execute, cancellation and termination with authenticated, bounded IPC. Check capability rejection, separate stdout and stderr, duplicate IDs, malformed input, trap, loop, flood and runner loss.
- [x] Package 15. Clone the clean in-memory template, retain state across calls and rewind explicitly. Reseed nonce and random sample on every clone and rewind. Check independent counters, 42,000 fresh identities and explicit rejection of durable checkpoints.
- [x] Package 16. Record [host metadata](docs/benchmarks/reference-host.md) and [timing distributions](docs/benchmarks/flash-baseline.md) for acquisition, artifact reads, boot, clone, first call, rewind and synchronous teardown. Enforce three-batch budgets and resource checks over 21,000 lifecycles.

On the reference VM, the median of batch medians was 1.477 ms for a warm
clone, 0.346 ms for rewind and 5.770 ms for synchronous teardown. Across
12 loopback samples, create through first echo took a median 4.836 ms with
spare capacity. Replenishing that capacity took 231.874 ms. Keep pool
replenishment separate when estimating burst performance.

The isolated runner consumes the pinned open-source engine for execution,
interrupts and snapshot operations. Orion implements the application contract,
lease checks, control API, supervision and qualification tests. The ordinary
model remains available. This record describes the original `flash.v1`
contract. Milestone 4 adds an opt-in profile with its own policy and tests.

### Goal

Run a minimal untrusted function in a Flash-powered sandbox, capture output, restore from a warm snapshot, and measure the true node-local latency.

### Files to create

```text
crates/orion-runtime-flash/
guests/flash-component/
third_party/upstreams.lock
third_party/checksums/
tests/conformance/runtime/flash/
tests/performance/flash-activation/
docs/compatibility/flash-function.md
docs/benchmarks/flash-baseline.md
docs/adr/0009-flash-version-pinning.md
```

### Steps

1. Pin a reviewed Flash engine release or commit using the external engineering dependency reference; record source, license, checksum, and compatibility notes.
2. Implement backend startup self-test and fail node admission if the Flash engine/KVM is unusable.
3. Create the smallest guest/component that accepts structured input and returns structured output.
4. Implement create, inspect, exec, cancel, snapshot, restore, and terminate through `RuntimeBackend`.
5. Register no filesystem or network host capability initially.
6. Capture stdout/stderr with strict byte limits.
7. Enforce memory and execution deadlines at both runtime and runner levels.
8. Create a tenant-empty post-initialization template snapshot, and qualify whether it supports in-process rewind, independent clone, or serialized restore.
9. For independently cloneable templates, restore each newly created sandbox from an isolated copy-on-write snapshot as supported by the pinned runtime. Preserve state across subsequent execs on the same sandbox; rewind only on explicit reset or a separate stateless invocation contract.
10. Regenerate per-instance nonce and random state after restore.
11. Map runtime failures to stable Orion errors.
12. Add a benchmark that separates:
    - runner acquisition;
    - guest load;
    - snapshot map/restore;
    - first guest call;
    - teardown.
13. Run leak and stress tests across tens of thousands of create/restore/terminate cycles in CI environments sized for the test.

### Required tests

- deterministic hello/echo function;
- malformed guest payload;
- guest panic/trap;
- infinite loop deadline;
- output flood;
- repeated snapshot restore has clean state;
- cloned sandboxes do not share random output or mutable state;
- backend version mismatch fails closed;
- runner death does not corrupt node;
- unsupported capability request is rejected before scheduling.

### Exit criteria

- Orion Flash passes the mandatory base suite and the explicitly advertised execution and snapshot suites; unimplemented durability or process features are rejected;
- warm restore benchmark is reproducible and stored with hardware metadata;
- no database or control-plane dependency exists in exec dispatch;
- no network or arbitrary host filesystem access is possible;
- benchmark regression threshold is enforced in non-flaky form.

### Important limitation

At this milestone Orion supports a fast function sandbox, not a general Linux computer. Do not market shell, arbitrary POSIX, browser, or package installation.

---

## Milestone 4 — Capability Brokers: Files, Network, Tools, and Secrets

**Complete for single-project Linux development · December 29, 2026.**
The [isolated API test](https://github.com/tanzil7890/orion/actions/runs/52632298906/job/162873470573) exercises two KVM workers and a
separate unprivileged broker. The [repository checks](https://github.com/tanzil7890/orion/actions/runs/52632299040) cover
the policy, adversarial inputs, file races, replay refusal, secret
exposure and checkpoint integrity. The [component benchmark](https://github.com/tanzil7890/orion/actions/runs/52631446334/job/162870556965)
retains the original thresholds for 21,000 cycles with the new guest.
These figures describe built-in functions. They exclude customer module
compilation, network requests and checkpoint I/O.

- [x] Package 17. Compile bounded typed project policies, reject unknown grants and stale revisions, sign policy bundles and bind every activation and command to a lease, payload, expiry and exact build.
- [x] Packages 18–19. Pre-open a private workspace, enforce read and write grants, refuse unsafe names and links, atomically replace files, sync barriers and test quotas and concurrent path replacement.
- [x] Package 20. Use a signed static resolver and pinned HTTPS GET. Check every address and redirect, enforce limits, account by sandbox and execution and deny raw sockets.
- [x] Package 21. Check a typed tool by schema digest, mediate short-lived development signing, persist revocation, block copies after raw exposure and verify journal exclusion and core limits.
- [x] Flash v2 extension. Validate and meter caller-provided Wasm inside the guest. Preserve the counter and workspace across fresh worker and broker processes, verify a new identity and consume the authenticated image once.

Follow the [operator guide](docs/security/capability-model.md) to select
`flash-brokered`, provision a policy, submit a module and exercise each
grant. The original `flash.v1` API and model remain available. The new ABI
accepts a 2 KiB module exporting `run(i32, i32) -> i32`. File and HTTPS
calls are explicit client operations. The guest has no native process,
WASI or socket access. The development control process and host key must
survive hibernation. Packages 22–23 remain open for the content-addressed
store, key management and recovery protocol.

### Goal

Add explicit, deny-by-default host capabilities without expanding the privileged node’s attack surface.

### Files to create

```text
api/proto/orion/v1/policy.proto
crates/orion-policy/
crates/orion-fs-broker/
crates/orion-net-broker/
crates/orion-secret-broker/
crates/orion-exec/
tests/conformance/capabilities/
tests/security/filesystem/
tests/security/network/
tests/security/secrets/
tools/protocol-fuzzer/
docs/security/capability-model.md
services/orion-broker/
docs/adr/0011-host-capability-brokers.md
docs/adr/0012-secret-exposure-and-checkpoint-eligibility.md
```

### Steps — policy

1. Define typed capability policy and stable reason codes.
2. Compile project policy into a signed/versioned node bundle.
3. Bind policy digest into activation and route tokens.
4. Enforce policy in control plane and again at data plane.
5. Add deny-by-default behavior for unknown capability fields.

### Steps — filesystem broker

1. Pre-open tenant-specific roots.
2. Implement descriptor-relative path resolution.
3. Add read-only and read-write mount descriptors.
4. Implement bounded file operations and quotas.
5. Add race-resistant symlink/path traversal tests.
6. Return guest paths, never host paths.
7. Add operation and byte accounting.

### Steps — network broker

1. Implement controlled DNS resolver.
2. Deny loopback, link-local, private, metadata, and node addresses by default.
3. Add hostname/IP/port allowlist policy.
4. Add redirect revalidation for HTTP.
5. Add connection, bandwidth, and response limits.
6. Attribute bytes to sandbox and exec session.
7. Keep raw sockets disabled.

### Steps — tools

1. Register typed host tools by immutable schema digest.
2. Validate input and output against schema.
3. Apply deadline, concurrency, output, and permission limits.
4. Run third-party host tools in a separate Wasm/process sandbox rather than in the broker process when appropriate.

### Steps — secrets

1. Add secret-reference interface and development fake provider.
2. Deliver short-lived material through the least persistent mechanism available.
3. Persist `SecretExposed` and `SnapshotBlocked` before delivering raw credentials. Maintain the taint until that lineage is destroyed; do not clear it on revocation or unmount.
4. Test log/crash-dump exclusion and verify tainted lineages cannot checkpoint or clone; use host-mediated tools for snapshot-capable workloads.
5. Implement revocation and lease expiry.

### Exit criteria

- every capability has contract, policy, conformance, and abuse tests;
- filesystem escape suite passes under concurrency;
- network SSRF suite passes for IPv4, IPv6, DNS rebinding, and redirects;
- raw-credential exposure prevents checkpoint creation in tests; synthetic credentials are absent from platform logs and approved template snapshots; scans are defense-in-depth, not proof for arbitrary guest memory;
- unknown policy versions fail closed;
- privileged node still does not parse guest file/network/tool payloads.

---

## Milestone 4.1 — Native Apple Silicon Flash development

**Complete for local development on the tested Apple M3.**
Use the [Mac guide](docs/compatibility/flash-apple.md) and
[ADR 0013](docs/adr/0013-native-apple-development.md). The Linux service and
the local command use the same guest source, bounded module ABI and pinned
SDK. The VM worker has no listener, broker grants or durable snapshot
interface. A separate development listener authenticates each module
request on loopback. There is no production backend.

- [x] Exercise [native HTTP](docs/adr/0033-private-apple-http.md) on the M3. Verify ten calls in fresh VMs including three guest refusals. Keep lifecycle operations modeled.

- [x] Build the ARM64 guest and a separate native host. Verify the original archives, guest and host locks, ELF entry point, data relocations and image digests. [Audit both target graphs](https://github.com/tanzil7890/orion/actions/runs/52682614932/job/163040081492).
- [x] Exercise the portable API on macOS. Reproduce the guest in two paths, sign only the ARM64 developer executable, verify its sole entitlement and [require refusal without virtualization](https://github.com/tanzil7890/orion/actions/runs/52682614932/job/163040081727).
- [x] Provide `just flash-mac-build`, `just flash-mac` and `just flash-mac-run` with bounded module input, a clean worker environment, a timeout and separate timing samples.
- [x] Run shared counter, rewind, identity refresh, fuel and Wasm assertions on [real Linux KVM](https://github.com/tanzil7890/orion/actions/runs/52682615004/job/163040081516). Retain the [workspace checks](https://github.com/tanzil7890/orion/actions/runs/52682620244), Linux service isolation, broker tests and performance thresholds.
- [x] [Verify two VM lifetimes and record timings](docs/benchmarks/flash-apple.md) on a physical M3 with macOS 26.5.2 and `kern.hv_support=1`. At `31c71b7`, both clean builds matched the ARM64 pin. The counter rewound from 2 to 1, both identity samples changed, 100 warm additions returned 42 and the fresh process returned −41.
- [x] Exercise custom modules and failure cases through the local launcher. Measure 1,000 disposable workers and 100,000 warm calls separately from Linux qualification.

A hosted ARM Mac reported `kern.hv_support=0`. Its refusal verifies the
negative path. It cannot establish successful guest execution. The first
native build also caught a digest difference between compiler hosts. Each
builder must match its own exact pin. Signed entitlement inspection requests
XML explicitly after the default display format failed to parse. Retain
Linux CI for KVM, cgroup v2, AppArmor, brokered operations and same-host
recovery. Do not use Mac timings to certify Linux latency or exchange
images between architectures.

---

## Milestone 5 — Local CAS and Durable Snapshot Engine

**Verified for same-host Linux Flash v2 development.** The
[real KVM run](https://github.com/tanzil7890/orion/actions/runs/52710757756/job/163132113740)
recovered a guest after replacement of both runners and the broker.
Recovery still requires the original control process, boot, host key and
locked workspace. See the [handoff](docs/development/implementation-status.md#milestone-5-handoff)
and [restore measurements](docs/benchmarks/snapshot-restore.md).

- [x] Steps 1–4. Canonical signed v1 metadata, typed descriptors, scoped
  store interface, local origin and cache, streaming checks and atomic admission.
- [x] Steps 5–6. Development key provider, interface for an external key
  service and authenticated encryption of memory and workspace objects.
- [x] Steps 7–9. Quiescent capture on the synchronous broker session,
  atomic publication and authenticated one-use recovery. Interrupted
  uploads, wrong tenants and altered data are rejected.
- [x] Step 10 for local storage. Strong reader pins, collection with a
  caller-supplied mark set, pressure eviction and crash recovery.
- [x] Step 11. [Offline inspector](docs/architecture/snapshot-format-v1.md#reproduce-the-contract)
  authenticates the manifest before displaying a bounded summary.
- [x] Step 12. Frozen signed metadata and encrypted v1 synthetic objects
  exercise compatibility without regenerating the data on read.
- [x] Step 13. Invalid signatures, every truncated prefix and single-byte
  mutations of the fixture, oversized fields and incompatible profiles.
- [x] Step 14. Clones of the clean template have independent identities.
  Both guest identity values change on restore. The original counter
  and files remain intact.

Collection remains a library operation. Separate maintenance services,
production key infrastructure, tenant checkpoint cloning, migration and
control-plane restart recovery remain out of scope. Mac snapshots stay process-local.

### Goal

Turn runtime snapshots into authenticated, encrypted, versioned Orion artifacts that can be cached locally and restored safely.

### Files to create

```text
api/proto/orion/v1/snapshot.proto
crates/orion-crypto/
crates/orion-artifacts/
crates/orion-cas/
crates/orion-snapshot/
services/orion-maintenance/
tools/snapshot-inspector/
tests/contract/snapshot-format/
tests/integration/snapshot-roundtrip/
tests/security/snapshot-parser/
tests/chaos/snapshot-commit/
docs/architecture/snapshot-format-v1.md
docs/operations/snapshot-corruption.md
docs/adr/0014-versioned-signed-snapshots.md
docs/adr/0015-content-addressed-local-cache.md
```

### Steps

1. Define snapshot manifest v1 and canonical encoding.
2. Define digest, size, media type, compression, and encryption metadata.
3. Implement local filesystem object-store adapter and cloud-compatible object-store port.
4. Implement streaming hash verification and atomic CAS admission.
5. Implement development key provider and production KMS interface.
6. Implement AEAD artifact encryption envelope.
7. Implement safe-point/quiesce coordinator across runtime, filesystem, network, and secret brokers.
8. Implement two-phase snapshot commit.
9. Implement restore validation before any artifact is mapped executable.
10. Implement snapshot pins and mark-and-sweep GC.
11. Implement `snapshot-inspector` that displays metadata without decrypting unauthorized content.
12. Add golden snapshots and backward-compatibility fixtures.
13. Add corrupt/truncated/oversized/fuzzed manifest tests.
14. Add clone reseeding verification.

### Exit criteria

- a backend qualified for durable snapshot serialization can snapshot, terminate the runner, restore in a new runner, and pass state tests; if the Flash engine cannot serialize the required state on the pinned release, disable durable hibernation and prove the backend-specific limitation before continuing;
- partial uploads never appear `Ready`;
- corruption is detected before execution;
- tenant authorization is cryptographically bound to artifact metadata;
- GC cannot remove pinned artifacts in race tests;
- snapshot restore benchmarks distinguish local cache hit, local miss, and remote fetch.

---

## Milestone 6 — Persistent Control Plane, Idempotency, Scheduler, and Reconciliation

**Complete for the verified development scope.** The [PostgreSQL adapter](docs/architecture/control-plane.md)
controls one enrolled Linux Flash v2 node in private qualification. The
[durable HTTP model](docs/adr/0031-postgres-development-http.md) remains
separate. Run `just test-postgres` for the PostgreSQL 16 regression suite.

- [x] Steps 1–2 for current lifecycle metadata. Ordered schema migrations,
  scoped foreign keys, typed columns, indexes, transactions, sandbox and
  operation repositories. Migration tests preserve the preceding data and query shapes.
- [x] Step 12 for these methods. Cross-organization and cross-project denial,
  role restrictions, row policies and connection reuse.
- [x] Package 24 fault checks. Concurrent writers, failed migrations,
  rollback on a second write, lost sessions and stale observations.
- [x] Package 25, steps 3–5. [Durable retries, operation journal and transactional outbox](docs/adr/0018-transactional-outbox.md).
- [x] Steps 12–13 for the new repository methods. Scoped reads and writes,
  conflicting retries, rollback at commit, process exit after two different
  commits, duplicate delivery, expired claims and stale reconciliation.
- [x] Package 26, steps 7–8 for qualified Flash creates. [Regional placement, resource reservations and fenced database leases](docs/adr/0029-regional-reservations.md).
- [x] Steps 10 and 12–13 for the placement adapter. Concurrent multi-project
  capacity tests, stale callback rejection, expiry and rollback of both fences.
- [x] Package 27, step 6 and the Flash create and failed activation paths
  of step 9. [Signed node enrollment, health reports and fenced activation](docs/adr/0027-node-recovery.md)
  on a private channel with an independently expiring process fixture.
- [x] Steps 10 and 12–13 for this adapter. [Restart, partitions, stale replies,
  ambiguous renewals and scoped discovery](tests/chaos/control-restart/reconcile.rs).
- [x] Steps 9–10 for scheduler stop, stale receipt refusal and explicit
  deletion after a confirmed [ephemeral stop](tests/chaos/control-restart/stop.rs).
- [x] Steps 9 and 11–13 in the PostgreSQL development model. [HTTP restart
  recovery](tests/contract/postgres_http_test.py), scoped pagination,
  optimistic concurrency, outage handling and durable retries for modeled
  create, hibernate, resume and delete.
- [x] [Managed ephemeral Linux Flash](https://github.com/tanzil7890/orion/actions/runs/53046577172/job/164258576620) passed signed renewal,
  independent expiry under agent pause, process exit verification, fenced
  replacement and broker loss. See [ADR 0030](docs/adr/0030-managed-flash-leases.md).
- [x] [Migration 7 and managed lifecycle recovery](tests/chaos/control-restart/checkpoint.rs)
  with PostgreSQL 16 and a controlled slot. The broker's independent
  writer record and one-use handoff passed portable tests.
- [x] Steps 9–10 and 12–14 for private, single-region Flash v2.
  [Real Linux KVM recovery](https://github.com/tanzil7890/orion/actions/runs/53052390378/job/164277639877)
  verified database outage, controller and node loss, independently fenced
  storage, one-use resume, stale lease rejection, stop and deletion.
  [Same-node limits](docs/adr/0032-managed-checkpoint-handoff.md) apply.
  Production serving, cross-host handoff and fleet failover remain disabled.

### Goal

Replace in-memory authority with PostgreSQL-backed state, transactional operations, node registration, scheduling, and convergent reconciliation for one region.

### Files to create

```text
crates/orion-store/
crates/orion-eventing/
crates/orion-placement/
migrations/control/
services/orion-control/src/reconcile/
services/orion-control/src/scheduler/
services/orion-control/src/idempotency/
tests/integration/postgres/
tests/contract/idempotency/
tests/chaos/control-restart/
docs/architecture/control-plane.md
docs/operations/database-failover.md
docs/adr/0017-postgres-metadata-authority.md
docs/adr/0018-transactional-outbox.md
```

### Steps

1. Create initial schema with tenant scoping, foreign keys, uniqueness, and indexes.
2. Implement repositories with explicit transaction boundaries.
3. Implement idempotency records and request hashes.
4. Implement operation event journal.
5. Implement transactional outbox and deduplicated consumers.
6. Implement node registration, capability report, heartbeat, and health state.
7. Implement pure placement filters and scores.
8. Implement reservation and assignment transaction with fencing increment.
9. Implement reconcilers for create, resume, hibernate, stop, delete, and failed activation.
10. Implement stale observation rejection.
11. Implement API pagination and optimistic concurrency.
12. Add tenant authorization query tests.
13. Add database outage, transaction retry, process crash, and duplicate event tests.
14. Keep one-region routing authority inside `orion-control` initially.

### Exit criteria

- duplicate HTTP requests and duplicate outbox delivery converge to one logical result;
- control service restarts during every lifecycle stage without orphaning logical state;
- scheduler never overcommits beyond configured reservation rules in concurrent tests;
- stale nodes cannot report readiness after reassignment;
- all tenant-scoped repository methods prove isolation;
- database migrations pass upgrade and rollback compatibility tests.

---

## Milestone 7 — Regional Edge and Direct Data-Plane Routing

**Verified for private Linux Flash v2 development.** Packages 28 and 29
cover a replaceable edge for one enrolled Linux Flash v2 node. At
`cd71fc9` the [KVM exercise](https://github.com/tanzil7890/orion/actions/runs/53063597764/job/164314221896)
continued with PostgreSQL stopped and the controller gone. Ordered
output resumed after edge replacement with the same VM identity and
counter. Both hibernate and stop revoked the old route. See
[verification timings and counters](docs/benchmarks/edge-dispatch.md). The
[trust decision](docs/adr/0019-short-lived-route-tokens.md) and
[drain procedure](docs/operations/edge-drain.md) apply to local Unix
channels.

At `703225c`, the [isolated Linux job](https://github.com/tanzil7890/orion/actions/runs/53249984472/job/164904786278)
recovered terminal output from encrypted node storage and reconnected
through an edge on another Linux kernel. The client and forwarding
channels used distinct mutual TLS identities. With PostgreSQL stopped,
the node served the last two frames without a second execution and
dispatched exactly two new guest reads. The worker stayed on its original
node. Both kernels shared one disposable runner.

- [x] Recover bounded [completed output](docs/adr/0034-terminal-stream-recovery.md) on the same boot and reject ambiguous restarts.
- [x] Verify [private node forwarding](docs/adr/0035-private-routing-transport.md) and [private client ingress](docs/adr/0036-private-edge-ingress.md) for one enrolled principal.
- [ ] Public production serving remains disabled until G5. Physical fleet failover, replicated replay and recovery after loss of trusted disk remain open.

### Goal

Remove control-plane/database dependencies from ready-sandbox execution and provide resumable, bounded streaming.

### Files to create

```text
services/orion-edge/
crates/orion-exec/
api/proto/orion/v1/routing.proto
sdk/typescript/   # internal preview client only at this stage
sdk/python/       # internal preview client only at this stage
tests/contract/exec-protocol/
tests/integration/edge-node/
tests/chaos/stream-reconnect/
tests/performance/exec-dispatch/
docs/architecture/data-plane-routing.md
docs/operations/edge-drain.md
docs/adr/0019-short-lived-route-tokens.md
```

### Steps

1. Implement route-token issue and offline verification.
2. Implement directory update stream from authority to edge replicas.
3. Maintain bounded in-memory sandbox-to-node routing cache.
4. Add one controlled lookup path on cache miss; never on steady-state hit.
5. Pool authenticated edge-to-node connections.
6. Implement bidirectional exec frames and flow control.
7. Implement reconnect cursor and bounded replay buffer.
8. Implement edge rate limits by principal, project, sandbox, and connection class.
9. Implement generation change invalidation.
10. Implement graceful edge drain and client retry hints.
11. Add dispatch latency histograms at every hop.
12. Prove execution remains available during control API restart when route state and token remain valid.

### Exit criteria

- ready-sandbox exec succeeds with PostgreSQL blocked;
- route-token validation is offline and benchmarked;
- stale generation/fence is rejected;
- slow clients cannot cause unbounded edge/node memory use;
- reconnect preserves bounded output ordering;
- edge replacement does not restart sandbox.

---

## Milestone 8 — Images, Templates, and Hermetic Builder

### Verified development scope

- [x] Steps 1–3. Sign scoped immutable Flash revisions. Resolve tags or digests in offline Linux OCI layouts and reject unsafe archives in the inspection worker. Inspected layers cannot supply executable guest bytes.
- [x] Steps 4 and 6. Reproduce the pinned guest byte for byte in a network-isolated build root and assemble the curated Flash v2 bundle. Trust is limited to the disposable qualification host.
- [x] Steps 7–9. Verify the pinned dependency inventory, audit, provenance, compatibility and signature. Capture before tenant input, check memory and restore independent KVM guests through the node admission path.
- [x] Steps 10–12. Exercise authenticated publication, monotonic rollout, deprecation, revocation, retention races and verified digest cache hits. See [the qualification record](docs/development/implementation-status.md#milestone-8-handoff).
- [ ] Step 5. Orion Light stays disabled pending its experimental runtime and compatibility tests under Milestone 11.
- [ ] Production admission needs independently trusted builds, key management and G5 qualification. The development catalog cannot launch a sandbox through the standard API.

### Goal

Create reproducible immutable inputs and warm templates without permitting untrusted build logic on control or node hosts.

### Files to create

```text
api/proto/orion/v1/image.proto
api/proto/orion/v1/template.proto
crates/orion-image/
services/orion-builder/
tools/image-inspector/
deploy/images/builder/
deploy/images/flash-guests/
tests/integration/image-build/
tests/security/malicious-image/
tests/compatibility/templates/
docs/architecture/image-pipeline.md
docs/security/supply-chain.md
docs/adr/0020-oci-ingestion-and-orion-manifest.md
docs/adr/0021-immutable-template-revisions.md
```

### Steps

1. Define Orion image and template manifests.
2. Accept OCI references for Linux images; resolve tags to digests.
3. Normalize and validate layer metadata, paths, sizes, compression, and architecture.
4. Build curated Orion Flash component bundles.
5. Build curated Orion Light artifacts only under experimental channel.
6. Run builds inside an isolated Orion Explore or equivalent builder sandbox once available; until then, builder output cannot be production trusted.
7. Produce SBOM, vulnerability report, provenance, compatibility report, and signature.
8. Enforce artifact admission policy on nodes.
9. Create sanitized warm snapshots only after initialization tests and secret scan.
10. Add template publication state: `draft`, `testing`, `published`, `deprecated`, `revoked`.
11. Add rollout and revocation mechanism for compromised templates.
12. Cache by immutable digest.

### Exit criteria

- production node accepts only admitted, verified artifacts;
- mutable tag changes cannot alter an existing sandbox/template revision;
- malicious archive path and decompression tests pass;
- every published template has provenance, SBOM, compatibility result, and signature;
- template snapshot contains no build credential or tenant data;
- builder compromise is included in the threat model and bounded by credentials.

---

## Milestone 9 — Persistent Filesystems and Named Volumes

### Goal

Provide documented persistence and durability barriers without introducing unsafe multi-writer behavior.

### Files to create

```text
api/proto/orion/v1/volume.proto
crates/orion-volume/
migrations/control/*volume*.sql
tests/conformance/volume/
tests/chaos/volume-writer-fencing/
tests/chaos/volume-segment-loss/
tests/performance/volume-barrier/
docs/architecture/volumes.md
docs/operations/volume-recovery.md
docs/adr/0022-single-writer-volume-fencing.md
docs/adr/0023-volume-durability-classes.md
```

### Steps

1. Implement ephemeral sandbox overlay for lightweight runtime.
2. Define `local`, `regional`, `read_only`, and `single_writer` classes.
3. Implement volume metadata and attachment state machines.
4. Acquire attachment lease and fencing token before mounting.
5. Implement append-only authenticated write segments or an equivalent durable journal.
6. Implement flush/barrier and manifest pointer update.
7. Implement recovery from last complete barrier.
8. Coordinate snapshot with volume barrier positions.
9. Implement detach, forced detach, and stale writer rejection.
10. Add compaction with crash-safe pointer swap.
11. Add quota and out-of-space behavior.
12. Add retention and deletion protection while snapshots reference volume positions.

### Exit criteria

- a stale writer cannot commit after reassignment;
- a successful regional barrier survives injected node failure;
- recovery ignores incomplete or corrupt trailing segments;
- detach/attach races converge;
- snapshot restores the documented volume position;
- compaction is crash-safe and does not block unboundedly.

---

## Milestone 10 — Orion Explore Full-Linux Compatibility Backend

### Goal

Support arbitrary Linux-oriented agent workloads through a hardened Orion Explore backend while preserving the same Orion API and lifecycle.

### Files to create

```text
crates/orion-runtime-explore/
guests/explore-agent/
deploy/images/linux-kernel/
deploy/images/linux-rootfs/
tests/conformance/runtime/explore/
tests/integration/explore-network/
tests/integration/explore-snapshot/
tests/security/explore-jail/
tests/performance/explore-activation/
docs/compatibility/explore-profile.md
docs/operations/explore-failure.md
docs/adr/0024-explore-linux-backend.md
```

### Steps

1. Pin a supported Explore engine release and matching jailer using the external engineering dependency reference.
2. Build a minimal supported Linux kernel with reproducible configuration.
3. Build a minimal static guest agent and immutable root filesystem.
4. Launch one Explore engine process per sandbox through jailer.
5. Create cgroup v2 limits before guest execution.
6. Create network namespace/TAP and egress policy.
7. Use vsock for host-to-guest control.
8. Implement guest ready handshake and protocol version negotiation.
9. Implement exec, signals, terminal, process supervision, and output limits.
10. Implement read-only root plus workspace volume; add writable-root strategy only after correctness tests.
11. Implement pause/snapshot/restore with device compatibility validation.
12. Encrypt/authenticate Orion Explore snapshot artifacts through Orion snapshot engine.
13. Reconfigure logs, metrics, routes, and guest connectivity after restore.
14. Add CPU compatibility domains and golden snapshot tests.
15. Keep the Explore engine default seccomp enabled and validate production binary mode.
16. Add browser/Playwright template only after resource and egress controls pass.

### Required compatibility tests

- shell and process tree;
- Python/Node package execution;
- file operations;
- signals and terminal resize;
- localhost inside guest without host escape;
- controlled outbound network;
- persistent workspace;
- hibernate/restore;
- node cleanup after guest kernel panic;
- fork bomb and memory pressure;
- guest attempts to access metadata/private host ranges;
- jail path and credential access denial.

### Exit criteria

- Orion Explore passes the same runtime and capability conformance suite where semantics apply;
- full-Linux workloads are selected through capability requirements, not hard-coded client knowledge;
- snapshots are verified/encrypted by Orion;
- production jailer/seccomp/network/cgroup configuration is automated and tested;
- unsupported device/snapshot combinations fail admission;
- Explore backend degradation does not affect Flash capacity pools.

---

## Milestone 11 — Orion Light Experimental Backend

### Goal

Offer curated Linux-application compatibility with lower startup overhead than the full Linux backend, while refusing to claim general compatibility prematurely.

### Files to create

```text
crates/orion-runtime-light/
guests/light/
tests/conformance/runtime/light/
tests/compatibility/light-python/
tests/compatibility/light-node/
tests/compatibility/light-posix/
tests/performance/light-activation/
docs/compatibility/light-profile.md
docs/adr/0025-light-experimental-gate.md
```

### Steps

1. Pin the component execution engine, lightweight-kernel integration, curated guest kernel, build tooling, and patches by digest using the external engineering dependency reference.
2. Record each upstream version in template compatibility metadata.
3. Build curated kernels/initrds for narrowly defined workloads.
4. Implement guest-ready and exec control through the Orion runtime adapter.
5. Route filesystem/network/tool access through Orion brokers where possible.
6. Implement snapshot/restore and clone reseeding.
7. Produce a syscall/POSIX compatibility matrix from automated tests.
8. Test Python and Node initialization separately from snapshot restore.
9. Measure cold initialization, warmed snapshot restore, first request, steady-state request, and memory density.
10. Expose only explicit `profile=light` in preview projects.
11. Never let `auto` select it until all GA gates pass.
12. Track upstream VFS/ABI changes and test upgrades with golden workloads.

### GA gate for this backend

All must be true before `auto` can select it:

- runtime conformance complete;
- filesystem and network security suite complete;
- supported-language matrix published;
- snapshot compatibility and rollback tested;
- no known data-leakage bug;
- independent security review complete;
- performance materially beats Orion Explore for target workloads on the same hardware;
- failure rate and tail latency meet target;
- upgrade and CVE response process documented;
- unsupported workloads are rejected before execution, or are routed to another qualified profile only during explicit `auto` admission when equivalent artifacts exist; never retry possibly side-effectful execution in a different profile.

### Exit criteria for milestone

The backend may remain `experimental`. Milestone completion means it is safely isolated, measured, and honest—not necessarily GA.

---

## Milestone 12 — Public SDKs, CLI, Console, File Transfer, and Preview URLs

### Goal

Make the stable v1 platform usable without exposing internal protocols or requiring users to implement retries and operations manually.

### Files to create

```text
sdk/typescript/
sdk/python/
cli/orion/
web/console/
tests/contract/sdk-typescript/
tests/contract/sdk-python/
tests/e2e/cli/
tests/e2e/preview-url/
docs/api/sdk-behavior.md
docs/api/retry-policy.md
docs/adr/0026-supported-sdk-contract.md
```

### Steps

1. Generate API models from reviewed schemas.
2. Add handwritten client layers with auth, timeouts, retries, idempotency, pagination, and operation waiters.
3. Add typed stable errors.
4. Implement exec streaming and terminal attach.
5. Implement resumable file upload/download with digest verification and quotas.
6. Implement CLI commands over public SDK only.
7. Implement `orion doctor` and useful safe diagnostics.
8. Implement preview URL registration through edge.
9. Add private-by-default previews and explicit public exposure.
10. Build console using public resource model and operation events.
11. Add SDK compatibility tests against current and previous server minor versions.
12. Publish examples for function, persistent workspace, Linux coding agent, snapshot/restore, and controlled egress.

### Retry policy

SDKs retry only when:

- operation is idempotent or has an idempotency key;
- error is marked retryable;
- deadline permits;
- backoff includes jitter;
- retry does not replay interactive stdin unexpectedly.

### Exit criteria

- SDKs pass generated and handwritten contract tests;
- CLI never calls internal node endpoints;
- terminal handles reconnect and backpressure;
- file transfer verifies content digest;
- preview routes invalidate on generation change;
- console actions are authorization-equivalent to SDK actions.

---

## Milestone 13 — Multi-Node Reliability, Capacity, Chaos, and Repair

### Goal

Operate one region across multiple failure domains with predictable recovery, draining, fairness, and bounded blast radius.

### Files to create

```text
tests/chaos/node-loss/
tests/chaos/network-partition/
tests/chaos/postgres-failover/
tests/chaos/object-store-outage/
tests/chaos/edge-loss/
tests/performance/scheduler-load/
tests/performance/node-density/
docs/operations/node-drain.md
docs/operations/node-loss.md
docs/operations/capacity-exhaustion.md
docs/operations/artifact-store-outage.md
docs/adr/0027-regional-failure-domains.md
```

### Steps

1. Implement scheduler partitions by region and bounded work queues.
2. Implement node heartbeat suspicion and independent verification.
3. Implement cordon, graceful drain, urgent drain, and security drain.
4. Implement checkpoint/recovery policy per sandbox class.
5. Implement edge and control horizontal scaling.
6. Add cache-aware placement without making cache state authoritative.
7. Add fair-share and project quotas.
8. Add overload shedding and explicit `resource_exhausted` responses.
9. Implement orphan and consistency repair loops.
10. Add optional external event transport only if PostgreSQL outbox throughput measurements justify it; preserve the eventing port.
11. Add chaos tests for duplicate, delayed, dropped, and reordered events.
12. Add load tests for create storms and exec concurrency.
13. Add capacity model and headroom alerts.
14. Exercise restore to a different compatible node.

### Exit criteria

- single-node failure cannot create a stale accepted volume writer;
- control/edge replicas can be replaced without stopping healthy sandboxes;
- create storm degrades through queues/rejections, not collapse;
- repair loops converge after injected partial failures;
- scheduler fairness and quota behavior are tested;
- recovery behavior matches published durability classes.

---

## Milestone 14 — Production Security, Identity, Supply Chain, and Compliance Foundations

### Goal

Replace all development trust shortcuts and complete the controls required for real untrusted multi-tenant workloads. Baseline security exists from Milestone 0; this milestone completes production enforcement and independent validation.

### Files to create or finalize

```text
docs/security/threat-model.md
docs/security/key-hierarchy.md
docs/security/secure-builds.md
docs/security/runtime-hardening.md
docs/security/data-retention.md
docs/security/incident-response.md
docs/operations/key-compromise.md
deploy/policies/
.github/workflows/security.yml
.github/workflows/release.yml
third_party/licenses/
tests/security/authorization-matrix/
tests/security/supply-chain/
tests/security/secret-leak-regression/
```

### Steps

1. Deploy workload identities and mutual TLS for internal services.
2. Implement node enrollment/attestation appropriate to infrastructure.
3. Integrate production KMS/HSM key wrapping.
4. Enforce route-token and artifact signing key rotation.
5. Generate and verify SBOMs and SLSA-compatible provenance.
6. Sign release binaries, images, guest artifacts, and manifests.
7. Enforce signature/provenance policy at deployment and node admission.
8. Establish host kernel/runtime patch and emergency rollout process.
9. Review production seccomp, LSM, systemd, network, and IAM policies.
10. Disable core dumps or route them through a controlled encrypted process.
11. Implement retention/deletion policy and legal hold pins.
12. Add immutable/tamper-evident audit storage strategy.
13. Conduct external penetration test and remediate findings.
14. Conduct abuse review for crypto mining, scanning, malware, credential theft, and denial of service.
15. Exercise key-compromise, node-compromise, and snapshot-leak incident runbooks.
16. Establish vulnerability disclosure and dependency upgrade SLAs.

### Exit criteria

- no development credentials or insecure modes exist in production configuration;
- every service has least-privilege identity and network policy;
- unsigned/unverified artifacts are rejected;
- external security findings are closed or formally risk-accepted;
- incident exercises produce evidence and follow-up actions;
- security owner signs multi-tenant GA gate.

---

## Milestone 15 — Multi-Region, Data Residency, Disaster Recovery, and GA

### Goal

Expand from a reliable region to a globally usable platform without placing global coordination on the execution hot path.

### Files to create

```text
docs/architecture/multi-region.md
docs/operations/region-outage.md
docs/operations/disaster-recovery.md
docs/operations/global-routing.md
tests/chaos/region-loss/
tests/e2e/cross-region-policy/
tests/performance/global-routing/
docs/adr/0028-multi-region-authority.md
```

### Steps

1. Define resource home region and data-residency rules.
2. Keep ready-sandbox execution region-local.
3. Implement global API routing to resource authority.
4. Replicate only metadata required for routing and disaster recovery.
5. Define cross-region snapshot copy as an explicit operation.
6. Encrypt artifacts with region/tenant-aware keys.
7. Prevent accidental scheduling outside allowed regions.
8. Define regional failover separately for:
   - control metadata;
   - artifact storage;
   - dormant checkpoints;
   - active sandboxes;
   - volumes.
9. Test region-loss behavior and published RPO/RTO by product tier.
10. Add customer-visible status and incident communication integration.
11. Complete load, chaos, security, compatibility, and rollback rehearsals.
12. Freeze public v1 breaking changes and publish deprecation policy.

### GA criteria

- all production backends have explicit status and conformance reports;
- SLO dashboards and paging alerts are active;
- every page has a runbook;
- capacity headroom and overload behavior are validated;
- backup restore and disaster-recovery exercises pass;
- previous production version rollback is rehearsed with snapshot compatibility;
- SDKs and API docs are complete;
- legal/license/security reviews are complete;
- no experimental backend is silently selected by `auto`;
- launch review records accepted risks and owners.

---

# 25. Detailed Testing Strategy

## 25.1 Test pyramid

### Unit tests

Pure behavior:

- state transitions;
- placement filters/scores;
- request normalization;
- error mapping;
- token claims;
- manifest validation;
- quota arithmetic;
- usage unit conversion;
- policy evaluation.

### Property and model tests

- arbitrary lifecycle event sequences;
- lease/fence interleavings;
- idempotency replay;
- snapshot manifest decoding;
- volume journal recovery;
- pagination stability;
- protocol frame segmentation;
- path normalization.

### Contract tests

- OpenAPI examples against server;
- protobuf compatibility;
- SDK against server matrix;
- node-runner protocol version negotiation;
- guest ABI compatibility;
- object-store behavior;
- KMS adapter behavior.

### Runtime conformance tests

Run the same suite against fake, Orion Flash, Orion Light, and Orion Explore, with capability-based expected skips. A skip must cite an explicit unsupported capability; hidden skips are forbidden.

### Integration tests

Use real PostgreSQL, object storage, node/runner, KVM, network namespaces, and guest artifacts.

### End-to-end tests

Exercise public SDK/CLI through public edge/control endpoints only.

### Chaos tests

Kill, pause, partition, corrupt, reorder, duplicate, exhaust, and restart components while asserting invariants.

### Security tests

Fuzz parsers and execute threat-specific regression suites.

### Performance tests

Separate microbenchmarks from end-to-end benchmarks and record hardware/environment.

## 25.2 Required CI tiers

### Every pull request

- format;
- Clippy/lints;
- unit/property tests;
- API lint and breaking check;
- generated drift;
- dependency/license/advisory scan;
- secret scan;
- fake-runtime contract/e2e;
- documentation link/check;
- a short protocol fuzz smoke test.

### KVM integration

On protected Linux/KVM runners:

- Orion Flash conformance;
- Orion Explore conformance once introduced;
- snapshot golden tests;
- isolation tests;
- node/runner cleanup stress;
- network namespace tests.

### Nightly

- longer fuzzing;
- sanitizer-compatible components;
- high-cycle snapshot restore;
- chaos subsets;
- kernel/runtime compatibility matrix;
- dependency update preview;
- storage corruption/recovery;
- benchmark trend collection.

### Release

- full suite;
- clean hermetic build;
- SBOM;
- provenance;
- signatures;
- artifact verification from a separate job;
- upgrade and rollback test;
- database migration rehearsal;
- golden snapshot read/write compatibility;
- image vulnerability policy;
- third-party notice generation.

## 25.3 Flake policy

- A flaky test is a defect.
- Quarantine requires owner, issue, reason, expiry, and retained visibility.
- Security and correctness gates cannot be quarantined to make release pass.
- Performance tests use statistical thresholds and controlled hardware rather than arbitrary single-run assertions.

---

# 26. Benchmark Program

## 26.1 Benchmark dimensions

For each backend, measure:

- cold host process start;
- pre-spawned runner acquisition;
- cold guest/template load;
- warm snapshot restore;
- first guest call;
- repeated call;
- snapshot creation;
- teardown;
- memory RSS/private dirty/shared mapped;
- CPU time;
- concurrent density;
- p50/p90/p95/p99/p99.9;
- error rate under load.

## 26.2 Artifact locality classes

Never mix these results:

1. `hot-memory` — metadata and pages already resident;
2. `local-nvme` — artifact local but not necessarily page-cache hot;
3. `regional-object-store` — remote fetch in same region;
4. `cross-region` — explicit copy/restore path.

## 26.3 Workload classes

- no-op/echo;
- JavaScript startup;
- Python interpreter startup;
- warmed Python imports;
- filesystem-heavy code;
- network call through allowlist;
- shell/process tree;
- browser startup;
- checkpoint with different memory sizes;
- persistent-volume flush.

## 26.4 Regression policy

- Store raw results and environment metadata.
- Compare to a moving reviewed baseline.
- Block statistically meaningful regressions in critical hot paths.
- Require an ADR or performance exception for intentional regression.
- Optimize p99 and resource density, not only p50.
- Treat security checks as required cost unless a safer equivalent replaces them.

---

# 27. API, Database, Runtime, and Snapshot Change Policy

## 27.1 Public API

- additive fields within v1;
- new enum values require clients to tolerate unknowns or use string enums;
- no semantic change under an existing field name;
- deprecation metadata and docs required;
- removal only in a new major version or explicitly versioned endpoint.

## 27.2 Protobuf

- never reuse field numbers or names;
- reserve removed fields;
- run breaking checks against last release;
- avoid required semantics that old clients cannot satisfy;
- bound repeated fields and bytes at service layer.

## 27.3 Database

Follow expand/migrate/contract. New code must tolerate mixed-version deployment during rollout.

## 27.4 Node-runner protocol

- explicit version negotiation;
- one previous compatible version during rolling upgrades where feasible;
- unknown required feature fails activation;
- optional features use capability bits;
- messages are bounded and authenticated by local transport identity.

## 27.5 Guest ABI

- version independently;
- template records exact ABI;
- host supports documented range;
- golden guests test old ABI behavior;
- security revocation may intentionally disable a vulnerable ABI with clear failure.

## 27.6 Snapshot format

- immutable versioned manifests;
- reader/writer compatibility table;
- converters are offline and verified;
- no in-place mutation;
- rollback considers snapshots written by canary version.

---

# 28. Release and Rollout Strategy

## 28.1 Environments

```text
development -> integration -> staging -> canary -> production
```

Artifacts are promoted by digest; they are not rebuilt independently for each environment.

## 28.2 Rollout order

A typical compatible release:

1. database expansion migration;
2. control-plane readers compatible with old/new;
3. edge compatible release;
4. node canary pool;
5. runner/runtime canary;
6. broader node rollout by failure domain;
7. writer behavior switch after readers are deployed;
8. migration backfill/verification;
9. contract cleanup in a later release.

## 28.3 Runtime canary

- dedicate canary node pool;
- route opted-in or synthetic workloads;
- compare success, latency, memory, leakage, and crash metrics;
- do not write a new snapshot format until rollback readers are proven;
- automatically stop rollout on fence, corruption, escape, data-loss, or severe tail-latency signals.

## 28.4 Rollback

Every release plan states:

- binary rollback path;
- database compatibility;
- route-token key compatibility;
- guest ABI compatibility;
- snapshot read compatibility;
- node drain behavior;
- artifact revocation behavior;
- what data could have been written in a newer format.

A release with no safe rollback requires explicit forward-fix approval and a maintenance plan before deployment.

---

# 29. Operational Runbooks Required Before GA

Create and exercise:

```text
API error-rate spike
scheduler backlog
capacity exhaustion
node heartbeat loss
node security quarantine
runner leak
KVM unavailable
Orion Flash crash regression
Orion Explore crash regression
snapshot corruption
snapshot restore failure
local CAS corruption
object-store outage
KMS outage/key disabled
route-token signing key compromise
service identity compromise
volume stale writer
volume barrier latency
volume corruption/recovery
PostgreSQL failover
migration failure
edge overload
preview URL abuse
usage ledger backlog
audit pipeline failure
telemetry disk spool full
region outage
artifact revocation
critical dependency CVE
```

Each runbook contains:

- user-visible impact;
- detection signal;
- immediate containment;
- diagnostic commands that do not expose secrets;
- safe remediation;
- rollback/restore;
- escalation owner;
- evidence to preserve;
- post-incident verification.

---

# 30. Future Extension Points

The architecture intentionally leaves room for more parts without breaking Orion.

## 30.1 Additional runtimes

New backends implement `RuntimeBackend` and conformance tests. Possible future classes:

- confidential microVM backend;
- GPU-isolated Linux backend;
- production macOS worker integration beyond the local Milestone 4.1 command
- browser-specialized backend;
- deterministic replay backend;
- remote customer-managed node backend.

No public API change is required when existing capability semantics remain the same.

## 30.2 Agent-native features

Future resources can include:

- agent sessions;
- shared agent workspaces;
- tool registries;
- MCP server hosting;
- workflow DAGs;
- batch jobs;
- scheduled jobs;
- durable queues;
- human approval checkpoints;
- model gateway;
- policy-governed browser profiles.

These should compose on top of sandboxes rather than be embedded into runtime adapters.

## 30.3 Storage evolution

The `VolumeStore` port allows later:

- replicated block service;
- distributed filesystem;
- snapshot-delta deduplication;
- cross-region replicas;
- read replicas;
- database-like durability tiers.

Keep v1 semantics conservative so stronger implementations can replace it.

## 30.4 Policy evolution

The typed internal policy model can later be backed by Cedar, OPA, or another reviewed engine. Nodes receive compiled bounded policy bundles; they do not call a remote policy engine on every filesystem or network operation.

## 30.5 Event transport evolution

The eventing port allows PostgreSQL outbox delivery to be replaced or augmented by NATS, Kafka, Redpanda, or cloud messaging after measured need. Domain events and deduplication semantics remain stable.

## 30.6 Confidential computing

Add a security class to placement and artifact release:

- attested host/VM state;
- tenant-bound key release;
- memory encryption/integrity where available;
- attestation evidence exposed to authorized clients;
- separate compatibility and performance tier.

Do not retrofit attestation as a boolean label without a complete key-release and verification design.

---

# 31. Anti-Patterns Orion Must Reject

1. **One giant orchestrator process** that owns auth, DB, KVM, filesystem, network, and user execution.
2. **Database lookup per exec frame**.
3. **Shared cross-tenant runner process by default**.
4. **String-only path sanitization**.
5. **Allow-all egress with a hostname log** presented as network security.
6. **Secrets in environment variables followed by memory snapshot** without blocking snapshots for the entire exposed lineage.
7. **Mutable image tags stored as runtime identity**.
8. **Snapshot files trusted because their object-store bucket is private**.
9. **Metrics used as the billing ledger**.
10. **A queue treated as exactly-once** without idempotent effects.
11. **State stored only in process memory** for distributed lifecycle.
12. **Runtime-specific public APIs** that prevent backend replacement.
13. **Unikernel backend marketed as arbitrary Linux before conformance**.
14. **Orion Explore snapshot used without Orion-managed encryption/integrity**.
15. **Production debug binaries or disabled seccomp**.
16. **Unbounded stdout, file upload, protocol frame, or telemetry buffer**.
17. **Deleting old schema in the same deployment that introduces new schema**.
18. **Hand-editing generated clients or protobuf output**.
19. **“Temporary” privileged mode with no compile-time production exclusion**.
20. **Benchmark claims without hardware, locality class, and percentile data**.

---

# 32. First Pull Requests in Exact Order

This sequence keeps every merge reviewable and avoids a massive initial branch.

- [ ] 1. **Repository contract and governance** — root files, ADR process, `AGENTS.md`.
- [x] 2. **Rust workspace and `xtask`** — build, format, lint, unit test.
- [x] 3. **CI and dependency policy** — PR checks, Cargo deny, generated drift.
- [x] 4. **Core IDs, metadata, errors** — `orion-domain`, `orion-errors`.
- [x] 5. **Sandbox and operation state machines** — property tests included.
- [x] 6. **Runtime API and fake backend** — first conformance harness.
- [x] 7. **OpenAPI/protobuf v1 seed** — generation and breaking checks.
- [x] 8. **In-memory control API vertical slice** — create/get/delete through fake runtime.
- [x] 9. **Idempotency and optimistic concurrency** — contract tests.
- [x] 10. **Node-runner protocol framing** — malformed-input tests.
- [x] 11. **Runner pool and process isolation** — fake runtime only.
- [x] 12. **Cgroup/namespace/fencing lifecycle** — cleanup stress.
- [x] 13. **Pinned Orion Flash dependency and self-test** — no user code yet.
- [x] 14. **Minimal Orion Flash guest exec** — authenticated API, isolated runner, deadline, cancellation and failure tests.
- [x] 15. **Orion Flash snapshot/restore** — clean clones, explicit rewind, fresh random state and durable-operation rejection.
- [x] 16. **Orion Flash performance baseline** — [recorded KVM measurements and regression budgets](docs/benchmarks/flash-baseline.md).
- [x] 17. **Typed capability policy** — deny-by-default.
- [x] 18. **Filesystem broker read-only** — path escape tests.
- [x] 19. **Filesystem broker writable overlay** — quota and race tests.
- [x] 20. **Network broker allowlist** — SSRF suite.
- [x] 21. **Secret broker development provider** — snapshot blocking tests.
- [x] 21a. **Native Apple Silicon development host** — [local CLI, build and refusal checks](docs/compatibility/flash-apple.md).
- [x] 21b. **Physical Mac acceptance** — [real M3 VM lifetimes and measurements](docs/benchmarks/flash-apple.md).
- [x] 22. **Snapshot manifest and local CAS** — [signed metadata, corrupt input, pin and eviction tests](docs/architecture/snapshot-format-v1.md).
- [x] 23. **Encrypted snapshot round trip** — [development key provider and broker recovery](docs/adr/0016-one-use-encrypted-checkpoints.md).
- [x] 24. **PostgreSQL schema and repositories** — [tenant, transaction and migration tests](docs/architecture/control-plane.md).
- [x] 25. **Transactional operation/outbox** — [process exit and replay tests](tests/chaos/control-restart/replay.rs).
- [x] 26. **Single-region scheduler and reservations** — [capacity races](tests/integration/postgres/reservation.rs) and [lease expiry](tests/integration/postgres/placement.rs) in the PostgreSQL adapter.
- [x] 27. **Node registration and activation reconciliation** — [private development adapter](docs/architecture/control-plane.md#signed-node-activation), [signed stop](tests/chaos/control-restart/stop.rs), [same-node recovery](tests/conformance/runtime/flash/recovery.py) and [durable HTTP model](docs/adr/0031-postgres-development-http.md).
- [x] 28. **Regional edge and route tokens** — [offline verification, bounded directory and authenticated node connections](docs/architecture/data-plane-routing.md).
- [x] 29. **Exec streaming and reconnect** — [flow control and replay](tests/chaos/stream-reconnect/reconnect.rs), [live drain and replacement](docs/development/implementation-status.md#milestone-7-handoff).
  - [x] [Private TLS routing](tests/integration/edge-node/remote.rs) and [bounded terminal recovery](tests/chaos/stream-reconnect/durable.rs) under a live assignment.
  - [x] [Apple developer HTTP](docs/compatibility/flash-apple.md#4-run-the-native-loopback-http-api) for trusted one-shot Wasm.
- [x] 30. **Image/template manifest and builder seed** — [private Flash v2 pipeline](docs/architecture/image-pipeline.md).
- [x] 31. **Offline OCI inspection** — [hostile layouts and expansion limits](tests/security/malicious-image).
- [x] 32. **Curated Flash bundle** — [rebuild, evidence, signature and admitted KVM restore](tests/integration/image-build).
- [x] 33. **Development catalog and retention** — [publication and collection](tests/integration/postgres/catalog.rs) and [HTTP contract](tests/contract/catalog_http.py).

Continue with package 34 in the PR 31–62 workbook in Section 37. Do not create one large “finish Orion” change.

---

# 33. Definition of Done for Any Feature

A feature is not done until all applicable items are true.

## Contract

- public/internal schema exists;
- versioning behavior is defined;
- errors are stable;
- unsupported behavior is explicit.

## Implementation

- bounded resources and deadlines;
- cancellation behavior;
- idempotency where retryable;
- privilege boundary respected;
- no backend-specific type leak.

## Testing

- unit tests;
- contract/conformance tests;
- failure and concurrency tests;
- abuse/security tests;
- KVM test if runtime-related;
- migration test if persistent.

## Operations

- metrics, logs, traces;
- alert or dashboard where needed;
- runbook;
- rollback;
- capacity impact.

## Documentation

- user behavior;
- limitations;
- compatibility;
- ADR for architectural change;
- changelog for public impact.

## Release

- artifact provenance and signatures;
- dependency/license policy;
- canary evidence;
- no unresolved critical/high issue without approved exception.

---

# 34. Initial Architecture Decision Records

Create these ADRs before implementation crosses the relevant boundary:

| ADR | Decision |
|---|---|
| 0001 | Rust monorepo and workspace policy |
| 0002 | Control plane separated from data plane |
| 0003 | Stable runtime adapter and capability-based public profiles |
| 0004 | Desired/observed state with reconciliation |
| 0005 | Deny-by-default host capability brokers |
| 0006 | Public API and protobuf versioning |
| 0007 | Idempotent mutations and operation resources |
| 0008 | One sandbox per untrusted runner process |
| 0009 | Orion Flash version pinning and upgrade policy |
| 0010 | Flash qualification |
| 0011 | Broker process and privilege boundaries |
| 0012 | Secret exposure and checkpoint eligibility |
| 0013 | Native Apple Silicon development |
| 0014 | Versioned signed snapshots |
| 0015 | Content-addressed local cache |
| 0016 | One-use encrypted checkpoints |
| 0017 | PostgreSQL as control metadata authority |
| 0018 | Transactional outbox and at-least-once events |
| 0019 | Short-lived signed data-plane route tokens |
| 0020 | OCI ingestion and Orion normalized image manifest |
| 0021 | Immutable published template revisions |
| 0022 | Single-writer volume fencing |
| 0023 | Explicit volume durability classes |
| 0024 | Orion Explore full-Linux compatibility backend |
| 0025 | Orion Light experimental gate and conformance policy |
| 0026 | Supported SDK behavior versus generated clients |
| 0027 | Regional failure domains and node recovery |
| 0028 | Multi-region authority and data residency |
| 0029 | [Regional reservations and control authority](docs/adr/0029-regional-reservations.md) |
| 0030 | [Managed Flash leases](docs/adr/0030-managed-flash-leases.md) |
| 0031 | [PostgreSQL development HTTP](docs/adr/0031-postgres-development-http.md) |
| 0032 | [Managed checkpoint handoff](docs/adr/0032-managed-checkpoint-handoff.md) |
| 0033 | [Authenticated Apple development HTTP](docs/adr/0033-private-apple-http.md) |
| 0034 | [Terminal stream recovery](docs/adr/0034-terminal-stream-recovery.md) |
| 0035 | [Private routing transport](docs/adr/0035-private-routing-transport.md) |
| 0036 | [Private edge ingress](docs/adr/0036-private-edge-ingress.md) |

---

# 35. Runtime Qualification and Design Implications

Orion's product profiles and runtime adapters are owned by Orion. A profile is a stable capability contract, not a commitment to a particular upstream engine. The separate engineering-only runtime dependency reference identifies candidate engines and original sources; use it at the integration work packages rather than copying supplier names or URLs into Orion's product plan or source identifiers. Actual dependency coordinates, release pins, provenance, copyright, notices, SBOMs and vulnerability records must remain truthful and complete.

## Orion Flash

- Qualify an embedded hardware-isolated component execution engine on the pinned Linux/KVM host. It must not pretend to be a full-Linux VM.
- Validate host-mediated filesystem, tool and network capabilities, cancellation, quotas, state retention and snapshot behavior against the exact engine version.
- Treat clean in-process rewind, independent sandbox cloning, and durable restore as separate benchmark and compatibility classes. An upstream microbenchmark is not Orion's remote API latency.
- Keep engine-specific types and calls in the private adapter implementation; expose only Orion types and capability contracts.

## Orion Light

- Qualify a modular lightweight application-specific guest kernel and its component-engine integration. Pin the complete kernel, integration, toolchain and patch set.
- Test each curated language/template separately for POSIX, filesystem, networking, guest ABI and checkpoint compatibility. Keep Light experimental until it passes the documented gates.
- Do not promise arbitrary Linux package installation, subprocesses or general Linux compatibility. Measure cold initialization, warm activation and first useful execution separately.

## Orion Explore

- Qualify a hardened full-Linux microVM engine with its matching process jail, one process per microVM, seccomp, cgroups and isolated device configuration.
- Validate snapshot compatibility, on-demand memory page restoration, disk and device configuration, CPU features, network reconnection, and rollback at the exact pinned versions.
- Orion owns snapshot authentication, authorization, encryption, packaging and lifecycle. A runtime snapshot does not automatically preserve live external network connections.

## Platform standards

- OpenTelemetry specification: <https://opentelemetry.io/docs/specs/otel/>
- SPIFFE/SPIRE: <https://spiffe.io/docs/latest/>
- SPIFFE Workload API: <https://spiffe.io/docs/latest/spiffe-specs/spiffe_workload_api/>
- OCI Image Specification: <https://specs.opencontainers.org/image-spec/>
- OpenAPI Specification: <https://spec.openapis.org/oas/latest.html>
- SLSA v1.2: <https://slsa.dev/spec/v1.2/>
- Sigstore/Cosign: <https://docs.sigstore.dev/quickstart/quickstart-cosign/>
- Linux cgroup v2: <https://docs.kernel.org/admin-guide/cgroup-v2.html>

Use standards where they reduce bespoke security and interoperability risk, but pin exact versions in Orion’s release metadata.

---

# 36. Final Build Principle

The correct first usable version of Orion is not a huge cloud platform with every feature. It is a narrow, rigorously tested vertical slice. A fake-runtime local demo is only a development fixture; the first real runtime release has narrower documented capabilities:

```text
public create API
  -> idempotent operation
  -> one-region placement
  -> isolated pre-spawned runner
  -> Orion Flash function restore
  -> bounded exec stream
  -> explicit filesystem/network capability
  -> encrypted checkpoint
  -> terminate and restore
  -> complete traces, usage, audit, and failure recovery
```

After this slice is correct, add images and durable volumes, Orion Explore for full-Linux compatibility, experimental Orion Light, SDKs and console, multi-node recovery, and finally multi-region operation. None of these features requires the public function execution contract to be rewritten.

The architecture succeeds when Orion can change its runtime implementation without changing the meaning of a sandbox—and when a failed node, duplicate request, hostile guest, corrupt snapshot, or future feature does not force the system to abandon its invariants.



---

# 37. Implementation Workbook — exact work packages and review gates

Use this section as the day-to-day execution checklist. Section 24 describes the full milestones; this workbook makes the order, small changes, dependency gates, and review evidence explicit. PR numbers are logical work packages, not GitHub issue numbers or dates. A blocked hardware or experimental path can be developed in parallel on a branch, but cannot become a dependency for production behavior before qualification.

## 37.1 First twelve PRs: exact source files and order

The following is a proposed concrete file layout. Create the listed files when their PR begins; other files and modules are introduced only by later work. A Rust crate's `Cargo.toml` and `src/lib.rs` are included whenever a new library is created. Place test-only utilities in test modules or `orion-testkit` without exposing them to production builds.

### PR 1 — governance and initial commit (G0)

**Paths:** root plan, `README.md`, `AGENTS.md`, `ARCHITECTURE.md`, `CONTRIBUTING.md`, `SECURITY.md`, `THIRD_PARTY_NOTICES.md`, `CHANGELOG.md`, `VERSION`, `.gitignore`, `docs/adr/0001-rust-monorepo.md`, `docs/development/implementation-status.md`.

1. Initialize the repository using Section 0.3A.
2. Record scope: a clean standalone product, Rust-first, one host initially, no competitor fork.
3. Put actual current status in `ARCHITECTURE.md`: no sandbox backend exists yet.
4. Establish branch protection and review rules in Git hosting when available. Do not require impossible CI checks before configuring them.
5. Record an owner decision on licensing rather than selecting a license silently.

**Verify:** Git diff contains only intended text files; no secrets, binaries or unreviewed licenses; review the invariants and non-goals. Commit and tag this repository baseline. **Rollback:** revert the PR, not the repository history. **Next:** PR 2 only.

### PR 2 — reproducible workspace and local commands (G0)

**Paths:** `Cargo.toml`, generated `Cargo.lock`, `rust-toolchain.toml`, `rustfmt.toml`, `clippy.toml`, `justfile`, `services/orion-control/{Cargo.toml,src/main.rs}`, `tools/xtask/{Cargo.toml,src/main.rs}`, `docs/development/local-development.md`.

1. Follow Section 0.3B; pin the exact toolchain and lockfile.
2. Implement version handling and nonzero exit for invalid arguments.
3. Implement `xtask check` to run format, clippy, unit tests and docs in order, propagating failures. `doctor` reports development prerequisites without changing settings.
4. Add the first unit test for argument parsing; do not launch an HTTP service yet.
5. Add `just` targets that delegate to these commands; make `just run-dev` call only the supported version/demo command until PR 8 introduces HTTP.

**Verify:** clean checkout; Cargo metadata; format/lint/test; version command; expected failure for bad flag. **Rollback:** the workspace can return to documentation-only without changing any external state.

### PR 3 — continuous integration and supply-chain baseline (G0)

**Paths:** `.github/workflows/pr.yml`, `.github/pull_request_template.md`, `.github/CODEOWNERS`, `.github/dependabot.yml`, `deny.toml`, `.config/nextest.toml`, `.cargo/config.toml`, `tools/xtask/src/check.rs`, `docs/development/ci.md`.

1. Pin GitHub Actions by reviewed commit, grant minimal token permissions, and never run fork code with deployment secrets or on privileged runners.
2. Run exactly the local `check` command plus dependency license/advisory and secret scans on unprivileged PR workers.
3. Add a separate trusted KVM test workflow only when PR 11–14 needs it; untrusted pull requests must not get access to privileged production hosts.
4. Make generated drift checks run only after code generation is introduced; do not claim inactive checks are passing.
5. Require formatting, lint, test and review on the protected main branch. Publish build checksums and source revision for development, not production signatures.

**Verify:** intentionally failing lint/test makes the workflow fail; a clean branch passes; workflow has no elevated permissions or secret exposure. **Rollback:** fix or revert CI changes without disabling an existing security gate to force a merge.

### PR 4 — identifiers, metadata, validated resource types and stable errors (G1)

**Paths:**

```text
crates/orion-domain/Cargo.toml
crates/orion-domain/src/lib.rs
crates/orion-domain/src/id.rs
crates/orion-domain/src/resource.rs
crates/orion-domain/src/capability.rs
crates/orion-domain/src/sandbox.rs
crates/orion-domain/src/operation.rs
crates/orion-errors/Cargo.toml
crates/orion-errors/src/lib.rs
crates/orion-errors/src/code.rs
crates/orion-errors/src/public.rs
crates/orion-domain/tests/validation.rs
```

1. Define distinct newtypes for organization, project, sandbox, operation and node IDs; do not accept an arbitrary string in place of a validated ID.
2. Define `ResourceVersion`, `Generation`, `Fence` separately, with checked increment behavior. A desired spec generation, an optimistic concurrency version and a node ownership fence are different concepts.
3. Define `SandboxSpec`, `RequiredCapabilities`, resource limits, profile, template reference, lifecycle status and operation model. Reject zero or overflowed limits, contradictory capabilities, unknown enum values, and oversized text.
4. Separate public-safe errors from internal causes. Initial stable codes include `invalid_argument`, `not_found`, `conflict`, `unsupported_capability`, `resource_exhausted`, `deadline_exceeded`, `outcome_unknown`, `unavailable`, and `internal`. User command failure is an execution result, not a transport error.
5. Add deterministic clock and ID interfaces only where needed for tests. No HTTP, database or VMM dependencies in either crate.

**Verify:** invalid ID, invalid resource bounds, overflow, serde round-trip, safe error output and dependency graph tests. **Rollback:** while unpublished, correct the reviewed model additively and update fixtures in the same PR; after release follow Section 27.

### PR 5 — lifecycle and operation reducer (G1)

**Paths:** `crates/orion-state-machine/{Cargo.toml,src/lib.rs,src/sandbox.rs,src/operation.rs,src/transition.rs,tests/lifecycle.rs,tests/model.rs}`, `docs/api/lifecycle.md`, `docs/adr/0004-desired-observed-state.md`.

1. Implement a pure function that consumes current resource state, authorized command/observation, and time supplied by the caller; returns next state and requested effects or a stable rejection. Reducer does not perform I/O.
2. Distinguish desired state (requested running, stopped/hibernated, deleted) from observed phase (pending, starting, ready, quiescing, etc.). Only legal observations with matching generation/fence may advance the observed phase.
3. Preserve deletion intent against late activation/ready events. Make terminal operations immutable except for explicitly modeled append-only audit corrections.
4. An accepted mutation records an operation and new resource version. An operation transitions through pending/running/succeeded/failed/cancelled according to its actual side-effect boundary. If an effect is uncertain, record `outcome_unknown` as a condition or typed error, keep reconciling while possible, and do not claim confirmed cancellation or retry an unsafe effect automatically.
5. Use table-driven tests for every transition and property tests for duplicate, delayed and out-of-order events. Use a deterministic seed recorded on failure.

**Verify:** transition coverage, rejected stale observation, deletion race, timeout/unknown outcome, terminal operation immutability. **Rollback:** revert reducer and fixtures together; no persistence or user API yet.

### PR 6 — runtime contract, registry, fake adapter and conformance (G1)

**Paths:**

```text
crates/orion-runtime-api/src/lib.rs
crates/orion-runtime-api/src/capabilities.rs
crates/orion-runtime-api/src/context.rs
crates/orion-runtime-api/src/instance.rs
crates/orion-runtime-api/src/exec.rs
crates/orion-runtime-api/src/snapshot.rs
crates/orion-runtime-api/src/backend.rs
crates/orion-runtime-api/src/registry.rs
crates/orion-runtime-fake/src/lib.rs
crates/orion-runtime-fake/src/backend.rs
crates/orion-runtime-fake/src/instance.rs
crates/orion-runtime-fake/src/faults.rs
crates/orion-testkit/src/lib.rs
crates/orion-testkit/src/clock.rs
crates/orion-testkit/src/runtime_conformance.rs
crates/orion-runtime-fake/tests/conformance.rs
```

1. Define Orion-owned runtime types and opaque handles; no upstream VMM types in the interface.
2. Define explicit execution variants (component/script invocation versus argv/process execution), with no silent conversion of untrusted strings into shell commands.
3. Define capabilities with separate flags for `script`, `process`, `pty`, `network_proxy`, `raw_tcp`, `filesystem`, `template_rewind`, `template_clone`, `durable_checkpoint`, `named_volume`, and `inbound_port`. Unknown requested capability is denied; a new flag defaults false on old backends. Runtime registry resolves an exact qualified template and backend once per sandbox generation.
4. Define instance-scoped deadlines, cancellation and error semantics. Exec results include exit reason and bounded captured output; live streaming is a later capability. Start with one active invocation per function sandbox. Do not implement arbitrary shell execution on the development host.
5. Implement a deterministic fake that returns modeled fixture results and faults: timeout, malformed result, lost activation response, crash, stale fence, and capacity failure. It may model stateful values and checkpoints in memory, but must not interpret arbitrary user code.
6. Implement reusable base and optional capability test suites; use a fake monotonic clock and deterministic fault hooks. Gate the fake backend in dev/test build configurations, and enforce release absence in CI rather than relying only on environment variables.

**Verify:** base lifecycle, duplicate termination, unsupported capabilities, output bound, cancellation, explicit reset, independent clone; no untrusted host command runner. **Rollback:** interface changes reviewed, all adapters updated together, fake release feature off.

### PR 7 — versioned wire contract and generated code (G1)

**Paths:** `api/openapi/orion-control-v1.yaml`, `api/proto/orion/v1/{common,error,operation,sandbox,exec}.proto`, `api/{buf.yaml,buf.gen.yaml,buf.lock}`, `crates/orion-api-types/src/{lib.rs,generated/,translate.rs}`, `tools/xtask/src/generate.rs`, `.github/workflows/api-compat.yml`, `tests/contract/fixtures/v1/`, `docs/adr/0006-api-versioning.md`.

1. Publish only the initial lifecycle schema needed by PR 8: create/get/list/delete sandboxes and get operation; model later endpoints in the handbook until implemented.
2. Define bounded payloads, typed errors, pagination, auth security scheme and operation response. Avoid embedding node-private protocol fields into public API representations. Reserve protobuf field numbers when retiring fields.
3. Use the OpenAPI document as HTTP contract authority and proto files for internal wire types. Handwritten translation converts generated messages into validated domain types. Do not duplicate business validation in code generators.
4. Pin generators and their inputs. Add `just generate` and drift detection; if generated code is not committed, compare generated build artifacts to contract fixtures instead. Record chosen generator and version in an ADR.
5. Establish last-released baseline; before the first release compare changes to the reviewed main branch rather than treating an absent baseline as a pass.

**Verify:** schema lint, code generation reproducibility, round-trip fixtures, missing/unknown field semantics and intentional breaking-schema rejection. **Rollback:** revert schema and translations as a unit; public compatibility required once published.

### PR 8 — first local API and in-memory reconciliation (G1)

**Paths:** `crates/orion-application/src/{lib.rs,ports.rs,create.rs,get.rs,list.rs,delete.rs,reconcile.rs}`, `crates/orion-testkit/src/store.rs`, `services/orion-control/src/{main.rs,bootstrap.rs,config.rs,health.rs,shutdown.rs,transport/mod.rs,transport/sandboxes.rs,transport/operations.rs,wiring/mod.rs}`, `tests/contract/`, `docs/development/local-api.md`.

1. Define storage ports requiring tenant and project scope for all resource lookups. Implement an in-memory dev store with a lock or transaction-like critical section for multi-record writes. Implement an in-memory reconciler that drives fake state only.
2. Bind the service to `127.0.0.1` by default. Use an explicit development principal and project, no anonymous production mode. Validate request shape and body sizes before domain conversion.
3. Create returns HTTP 202 with stable IDs and an operation; GET observes status. List is scoped and paginated. Delete requests desired deletion; late activation cannot resurrect it. Implement structured errors and request IDs.
4. Track background tasks, bound the operation queue, and shut down deterministically. No process spawns for guest code and no KVM required.
5. Add `/health/live` and `/health/ready`; readiness reflects the dev store and fake adapter initialization, not production capacity.

**Verify:** integration test starts HTTP on ephemeral loopback port, creates one sandbox, polls to ready, lists, deletes and observes terminal state. Add invalid argument and unauthorized cross-project requests. **Rollback:** stop local binary; in-memory state is disposable by documented design.

### PR 9 — retry safety and optimistic concurrency (G1)

**Paths:** `crates/orion-application/src/idempotency.rs`, `crates/orion-application/src/update.rs`, `crates/orion-testkit/src/store.rs`, `services/orion-control/src/transport/idempotency.rs`, `tests/contract/idempotency.rs`, `tests/contract/concurrency.rs`, `docs/adr/0007-idempotent-operations.md`.

1. Scope key by tenant/principal/method/normalized resource route; hash canonical validated semantic input using a versioned canonicalizer. Persist the association with logical result/operation inside the same store transaction. Recheck authorization before any cached response.
2. Same key plus same request returns the existing operation; same key plus different request returns 409. Concurrent duplicate requests produce one logical effect.
3. Implement resource-version conditional updates. Return a precondition error for a stale version without performing side effects.
4. Make expiry longer than documented retry windows; retain tombstones or reject stale keys as needed to prevent recreation after operation/resource retention expiry.

**Verify:** duplicate sequential/concurrent create, lost HTTP response then retry, conflicting key, cross-tenant scoping, stale version, terminal operation. **Rollback:** preserve key records and response semantics when moving to PostgreSQL later.

### PR 10 — bounded node/runner protocol (G1→G2)

**Paths:** `api/proto/orion/v1/{node,routing}.proto`, `crates/orion-protocol/src/{lib.rs,framing.rs,negotiation.rs,activation.rs,error.rs}`, `crates/orion-protocol/tests/{framing.rs,version.rs}`, `tools/protocol-fuzzer/`, `docs/architecture/node-runner.md`.

1. Define request ID, protocol version, maximum frame length, operation kind, tenant/project, sandbox, generation/fence and relative deadline. Use checked sizes before allocating and reject unknown incompatible versions. Use Unix sockets with OS-level peer authorization; typed messages over an authorized channel do not substitute for authentication.
2. Add codec tests for partial reads, malicious lengths, invalid UTF-8 where applicable, unknown fields, mismatched response IDs and bounded backpressure. Avoid accepting guest frames in the privileged supervisor.
3. Model activation descriptor and owned file descriptors/artifact references separately; verify descriptor provenance before handing it to a runner. Never deserialize a native object or an untrusted pointer.
4. Establish cancellation messages and distinguish dispatch timeout from confirmed termination. Add fuzz harness for parser without KVM.

**Verify:** deterministic parser corpus, round-trip, version-negotiation, overflow, bounded allocation and malformed frame rejection. **Rollback:** maintain old/new protocol compatibility until coordinated rollout or drain incompatible nodes.

### PR 11 — node supervisor and one-tenant runner boundary (G2)

**Paths:** `services/orion-node/src/{main.rs,bootstrap.rs,config.rs,supervisor.rs,pool.rs,activation.rs,cleanup.rs,journal.rs,health.rs}`, `services/orion-runner/src/{main.rs,bootstrap.rs,protocol.rs,instance.rs,watchdog.rs,cleanup.rs}`, `deploy/systemd/`, `deploy/local/node-config.toml`, `tests/integration/node-runner/`, `docs/adr/0008-one-sandbox-per-runner.md`.

1. Start the node as a control service with minimal host privileges; it does not run guest code or parse arbitrary user data. Create tenant-empty pre-spawned runner processes via an authenticated local channel. Before activation, each runner is assigned exactly one sandbox.
2. Define resource acquisition and cleanup as reverse-order steps with an explicit local journal. Journal includes sandbox, generation/fence, process identity resistant to PID reuse, resource handles, and state transitions. Journal entries are not authority for reassignment.
3. Authenticate peer using OS credentials; runner receives no platform database credential, KMS root key or broad artifact-store credential. Hand off only scoped descriptors and capability endpoints.
4. Route fake activation and execution via this protocol; when runner is killed, report error and reconcile. Runner exits on termination; do not recycle it across tenants. Start a watchdog for hard deadlines.
5. Build orphan scanner that reconciles process/cgroup/namespace state after restart. Quarantine unrecognized state; never delete host paths inferred from untrusted sandbox IDs.

**Verify:** create/exec/terminate fake over the real boundary; kill runner; kill supervisor; stale command; malformed runner message; descriptor and process leaks; cleanup after restart. **Rollback:** use dev-mode local API only, drain experimental nodes, leave public protocol unchanged.

### PR 12 — host resource controls, fencing and fail-closed node admission (G2)

**Paths:** `services/orion-node/src/host/{mod.rs,cgroup.rs,namespace.rs,limits.rs,identity.rs,admission.rs}`, `services/orion-node/src/lease.rs`, `services/orion-runner/src/watchdog.rs`, `tests/security/runner-isolation/`, `tests/integration/node-runner/cleanup.rs`, `docs/security/node-hardening.md`.

1. On a dedicated Linux test host, prepare cgroups and namespaces before handing guest descriptors to runner. Set CPU, memory, pids, file descriptors and disk/I/O constraints; account for host/VMM overhead. Enforce `no_new_privs`, minimal privilege, restricted seccomp/LSM policy and no core dumps as applicable. Test the exact host kernel/configuration. Unsafe FFI is isolated and reviewed in the owning adapter, never domain code.
2. Implement lease-local expiry using a monotonic clock, conservative margin, and hard stop. Validate generation/fence on mutations. During local development the control authority is simulated; distributed atomic enforcement arrives in PR 26–27.
3. Never grant a runner broad ambient access to the host; `/dev/kvm` and other required resources are explicitly provided only for the qualified VMM path. Deny credential files, unexpected sockets and network routes.
4. Implement admission self-test that refuses real runtime mode if host restrictions are missing. Do not recommend disabling host hardening or relaxing file permissions to pass tests. Development mock remains separate and loopback only.
5. Stress teardown: process group/cgroup emptied, mounts and network objects released, local quota accounting decremented, temporary data removed and journal records resolved.

**Verify:** actual Linux host tests, memory/CPU/pids quotas, expired lease hard-stop, forbidden path access, denied network, repeated cleanup with zero leaked owned resources. Mark KVM-specific evidence unavailable if it was not run; never substitute macOS fake tests. **Rollback:** cordon/drain test node and disable real runtime flag, no live tenant migration.

## 37.2 First real-runtime integration: PRs 13–16

These are the first PRs allowed to depend on Orion Flash. They are deliberately small. Keep the host setup and test fixture isolated; no arbitrary guest access, customer workloads, internet egress or tenant secrets during qualification.

| PR | Primary paths | Implementation and evidence |
|---|---|---|
| 13 | `third_party/upstreams.lock`, `crates/orion-runtime-flash/src/{lib.rs,config.rs,backend.rs}`, `docs/compatibility/flash-function.md`, `docs/adr/0009-flash-version-pinning.md` | Evaluate actual available release and upstream license; record commit/checksum; build upstream hello guest on Linux/KVM; pin transitive inputs; implement probe that fails on missing hypervisor; verify clean rollback to fake dev. No performance promise. |
| 14 | `guests/flash-component/`, adapter `src/{guest.rs,exec.rs,errors.rs}`, `tests/conformance/runtime/flash/` | Implement bounded echo or component invocation, normalized result, output limit, timeout and runner watchdog. Qualify script interface, state retention and cancellation. Do not expose process/PTY flags. |
| 15 | adapter `src/{template.rs,snapshot.rs,compatibility.rs}`, `tests/conformance/runtime/flash/snapshots.rs` | Warm tenant-empty guest; prove reset vs stateful exec; qualify in-process vs independent clone and serializable snapshot; use fresh nonce/entropy and test mutable-state isolation across clones. Reject unsupported durable checkpoint. |
| 16 | `tools/benchmark/`, `tests/performance/flash-activation/`, `docs/benchmarks/flash-baseline.md` | Benchmark node-local restore and first useful exec, including runner acquisition, resident vs disk artifacts and p99 tail. Record pinned versions and hardware. Establish reproducible baseline and regression thresholds. If targets are missed, profile before adding services. |

A successful G2 demonstration is one real guest invocation followed by a second invocation on the same state, explicit rewind/clone from a clean template, and cleanup. It is not a hosted Blaxel alternative yet. The only performance claims permitted are measured on the reference host, with the workload and locality described.

## 37.3 PRs 17–30: capability and production-control foundations

Use the exact work package names in Section 32. Each must preserve G2's execution benchmarks and conformance. The following records the file-level entry points and additional acceptance checks (the detailed requirements are in Milestones 4–8):

| PR | File-level entry points | Acceptance evidence |
|---|---|---|
| 17 | `crates/orion-policy/src/{model,bundle}.rs`, `api/proto/orion/v1/policy.proto` | Signed bundles, canonical policy, scope and expiry checks, strict inputs. |
| 18 | `crates/orion-fs-broker/src/lib.rs`, `tests/security/filesystem/mount.rs` | Pre-opened root, single-component resolution, link and race tests. |
| 19 | `crates/orion-fs-broker/src/lib.rs`, `services/orion-broker/src/calls.rs` | Private writable overlay, bounded files, atomic replacement and sync. |
| 20 | `crates/orion-net-broker/src/lib.rs`, `tests/security/network/proxy.rs` | Signed records, public destinations, redirect checks, bounded TLS fetch. |
| 21 | `crates/orion-secret-broker/src/lib.rs`, `crates/orion-exec/src/lib.rs`, `services/orion-broker/src/{service,store}.rs` | Schema-bound tools, reference signing, revocation, durable taint and copy refusal. |
| 22 | `orion-artifacts/src/{descriptor.rs,store.rs}`, `orion-cas/src/{admit.rs,pin.rs,evict.rs}`, `orion-snapshot/src/manifest.rs` | Streaming digest checks, race-safe pins, corrupt artifact rejection. |
| 23 | `orion-crypto/src/{envelope.rs,keys.rs}`, `orion-snapshot/src/{commit.rs,restore.rs,eligibility.rs}` | Authenticated encrypted snapshot round-trip on a qualified backend; interruption, corruption, and wrong-tenant negative tests; no unsupported persistence claim. |
| 24 | `migrations/control/0001_*.sql`, `orion-store/src/{pool.rs,repository.rs,models.rs}` | Real transactional metadata store; tenant scoping; migration test on new and prior schema. |
| 25 | `orion-eventing/src/{outbox.rs,dispatcher.rs}`, `orion-store/src/{idempotency.rs,operations.rs}` | Atomic operation + idempotency + outbox; crash-after-commit replay; at-least-once effect dedup. |
| 26 | `orion-placement/src/{filter.rs,score.rs,reservation.rs}`, `orion-store/src/leases.rs` | Concurrent reservations cannot overcommit hard memory/slots; atomic fence increment; expired authority behavior. |
| 27 | `orion-control/src/wiring/reconcile.rs`, `orion-node/src/{registration.rs,heartbeat.rs,journal.rs}` | Durable desired/observed reconciliation across control/node restart, late callback and partition. |
| 28 | `orion-edge/src/{main.rs,auth.rs,directory.rs,proxy.rs}`, `orion-crypto/src/route_token.rs` | Offline token validation, bounded revocation/cache window, stale-generation/fence rejection. |
| 29 | `orion-exec/src/{session.rs,stream.rs,replay.rs,limits.rs}`, `orion-edge/src/transport/exec.rs` | Bounded streams, ordered frames, reconnect/loss reporting, timeout and cancellation semantics. |
| 30 | `orion-image/src/{manifest.rs,oci.rs}`, `orion-builder/src/{main.rs,build.rs,verify.rs}` | Immutable manifests, pinned sources, isolated builder seed, no public arbitrary-image admission. |

`orion-*` shorthand in this table means the matching directory under `crates/` or `services/` from Section 8. Migrations are append-only; choose concrete monotonically ordered filenames at the time each migration is added. New tool/broker operations remain disabled until their capability and abuse tests pass. Tool capability dispatch is implemented alongside the capability policy/broker PRs, not as an unbounded arbitrary host function registered by users.

## 37.4 PRs 31–62: finish the production platform without destabilizing the core

The following work packages complete Milestones 8–15. Each assumes previous **relevant** gates passed, not that every optional runtime is finished. Each PR has a bounded code area and one primary testable result. For a migration or protocol change, include its additive transition and rollback in that PR, or split it into additional expand/backfill/contract PRs.

| PR | Milestone | Work package / primary paths | Merge evidence and activation guard |
|---|---|---|---|
| 31 | 8 | `orion-image/src/{unpack.rs,validate.rs,registry.rs}` — safe OCI ingestion | Digest/media/architecture checks; traversal and decompression bomb rejection; isolated build workers only. |
| 32 | 8 | `orion-builder/src/{guest_artifact.rs,template.rs,publish.rs}` — qualified template publication | Hermetic build inputs, SBOM, signed compatibility report, tenant-empty warm snapshot; publish immutable revision only. |
| 33 | 8 | `orion-control` image/template API and migration; `orion-maintenance` retention | Revocation stops new activations; pins survive concurrent garbage collection; prior template revisions still readable where safe. |
| 34 | 9 | `orion-volume/src/{model.rs,attach.rs,fence.rs}` — volume classes and single-writer leases | Explicit local vs regional durability; concurrent attach denied; detach/lease-expiry races. No multi-writer mode. |
| 35 | 9 | `orion-volume/src/{journal.rs,barrier.rs,recover.rs}` — durable commit protocol | Atomic data+manifest barrier with fence enforcement; acknowledged barrier survives stated node-failure class. |
| 36 | 9 | `orion-volume/src/{compact.rs,repair.rs}`, `orion-maintenance` volume GC | Crash/replay, old-segment retention, quota and snapshot pins, recovery from partial writes. |
| 37 | 10 | `orion-runtime-explore/src/{lib.rs,backend.rs,config.rs,jailer.rs}` — pinned VMM and jailer | Exact version and hashes, Linux/KVM self-test, host isolation profile, no production launch without jailer constraints. |
| 38 | 10 | `guests/explore-agent/`, adapter `src/{guest.rs,vsock.rs}` — Linux guest boot and ready | Minimal kernel/rootfs and typed agent ABI; arbitrary user code cannot impersonate privileged host; ready probe and version negotiation. |
| 39 | 10 | adapter `src/{process.rs,pty.rs,signals.rs,exec.rs}` — real argv and terminal | Process tree, exit codes, bounded output, interrupt/kill, timeout, terminal resize, no host shell injection. |
| 40 | 10 | adapter `src/{rootfs.rs,network.rs,volumes.rs}` — Linux I/O integration | Read-only base/private overlay, namespace/TAP policy enforcement, denied metadata access and durable volume barrier integration. |
| 41 | 10 | adapter `src/{snapshot.rs,devices.rs,compatibility.rs}` — Linux checkpoint | Encrypted manifest, matching device state, CPU domain, fresh route and guest identity; sockets explicitly reconnect. Test terminate/restore on qualified hosts. |
| 42 | 10 | `tests/compatibility/explore/`, `tests/performance/explore/`, `docs/compatibility/explore-profile.md` | Curated Python/Node/shell/package workloads, capacity and attack tests. Enable Explore preview only for conforming templates. |
| 43 | 11 | `orion-runtime-light/src/{lib.rs,backend.rs,config.rs}`, `guests/light/` | Pin actual integration and kernel; qualify one Linux program first; separate isolated experimental pool; no auto selection. |
| 44 | 11 | adapter `src/{exec.rs,snapshot.rs,compatibility.rs}`, `tests/compatibility/light-*` | Explicit syscall and filesystem/network semantics, cold/warm measurement, independently qualified snapshot behavior. Remain experimental if missing any required capability. |
| 45 | 12 | `sdk/typescript/{src/,tests/,package.json}` | Generated low-level client plus handwritten lifecycle, exec and retries; consumer integration tests against G4 API. |
| 46 | 12 | `sdk/python/{src/,tests/,pyproject.toml}` | Sync/async semantics, stable errors, bounded retries and cancellation; Python typing, build and consumer tests. |
| 47 | 12 | `cli/orion/src/{main.rs,config.rs,sandbox.rs,exec.rs,doctor.rs}` | Create/get/exec/files/delete through the same SDK contract; secrets not printed; nonzero exit for failure. |
| 48 | 12 | `orion-edge/src/transport/files.rs`, file transfer API | Chunked, bounded, tenant-scoped read/write, atomic finalize, upload resume policy, quota and abuse tests. |
| 49 | 12 | `orion-edge/src/preview/{routes.rs,proxy.rs,auth.rs}`, preview API | Authenticated port exposure, host validation, rate limits, generation invalidation, no open proxy. Public exposure opt-in only after qualification. |
| 50 | 12 | `web/console/` — sandbox/template/operation dashboard | Use public API only; authorization parity, CSP/CSRF/session design, no credentials in client logs; smoke browser tests. |
| 51 | 12–13 | `orion-metering/src/{event.rs,spool.rs,aggregate.rs}`, `migrations/ledger/` | Immutable dedup usage records, integer units and corrections, tenant-scoped audit, durable bounded spool and replay. |
| 52 | 13 | `orion-placement/src/{pressure.rs,fairness.rs,locality.rs}`, node `src/pool.rs` | Hard reservation caps, warm-runner pool bounds, cache-aware placement, fairness, capacity exhaustion errors. |
| 53 | 13 | `orion-control` node health/reassignment + lease authority | Partition old node, terminate on expiry, fence old writer at storage, recover from last durable checkpoint; never double-own. |
| 54 | 13 | `orion-node/src/drain.rs`, `orion-maintenance/src/repair.rs` | Graceful drain, orphan repair, restart reconciliation, user-visible loss boundary, no destructive cleanup of unknown resources. |
| 55 | 13 | `tests/chaos/`, `tests/performance/`, `docs/operations/capacity.md` | Run multi-node fault injection, sustained load and tail-latency, verify isolation and bounded overload; record pass/fail evidence. |
| 56 | 14 | `orion-identity/src/{principal.rs,api_key.rs,oidc.rs,workload.rs}`, enrollment and auth migrations | Production identity, short-lived credentials, project role tests, revocation window, key rotation. Fake/dev identity excluded from release. |
| 57 | 14 | `orion-crypto` production KMS, `deploy/policies/`, artifact admission | No production trust of unsigned artifact; scoped identities, key separation, encrypted tenant state and restore authorization. |
| 58 | 14 | `deploy/systemd/`, `deploy/images/`, `.github/workflows/release.yml`, `tools/release/` | Reproducible signed releases, SBOM and provenance, host hardening, patch/canary process; verify release dependency graph. |
| 59 | 14 | `tests/security/`, `docs/security/threat-model.md`, `docs/operations/` | Independent security review, pen test on restricted staging, vulnerability remediation, incident and key-compromise drill. **G5** only after evidence and signoff. |
| 60 | 15 | `deploy/terraform/`, region directory, per-region control/edge | Region-scoped authority, explicit residency, local placement, no implicit cross-region writes; verified failover and isolation. |
| 61 | 15 | `docs/operations/disaster-recovery.md`, backup/restore and compatibility gates | Restore database/object metadata and tenant state from backup, RPO/RTO tests, key recovery, regional loss exercise. |
| 62 | 15 | `docs/compatibility/`, SLO dashboards, GA checklist, release manifests | Validate every enabled tier, measured latency and availability, error budgets, support policy, security signoff and rollback. Publish only qualified features. |

Go and Rust SDKs, browser-specific templates, batch/MCP services and other optional features may follow GA or be advanced through the extension workflow in Section 37.7; they are not hidden prerequisites for the first production release. If a PR is too large to review or changes multiple trust boundaries, subdivide it with suffixes such as 41a/41b; update the status document. No fixed deadline is assumed.

## 37.5 Define the capability contract before benchmarking

A key risk is comparing Flash's function rewind with a full Linux VM cold start. Orion shall report separate capabilities and measurement classes. The following is the intended feature matrix for the runtime admission registry. `Qualify` means implement and test before exposing; it is not a claim that the upstream project has already delivered every item. `No` means reject by design. `Experimental` means opt-in and version/template-specific until qualified.

| Capability | Orion Flash (`flash`) | Orion Light (`light`) | Orion Explore (`explore`) |
|---|---|---|---|
| Script/component invocation | Qualify first | Experimental | Qualify through packaged interpreter |
| Persistent interpreter state between calls | Qualify | Experimental | Qualify via long-lived process |
| Arbitrary argv process tree / POSIX shell | No in initial function contract | Experimental, subset only | Qualify |
| PTY and process signals | No initially | Experimental | Qualify |
| Host-mediated files | Qualify | Experimental | Qualify via guest agent/workspace |
| HTTP/tool proxy | Qualify | Experimental | Qualify |
| Raw TCP with guest network stack | No initially | Experimental only if supported | Qualify with host policy |
| Inbound preview port | No initially | Experimental only if supported | Qualify |
| Clean in-memory reset | Qualify | Experimental | Not an implicit exec feature |
| Independent warm template clone | Qualify separately | Experimental | Qualify |
| Durable checkpoint across new runner | Qualify separately; otherwise disabled | Experimental | Qualify with compatibility domain |
| Arbitrary Linux packages, browser or compilers | No | Curated subset, no general promise | Qualify per template and resource policy |
| Named volume with acknowledged durability | Qualify through broker | Experimental | Qualify through guest/device contract |
| Raw secret delivery and full checkpoint together | No in v1 | No in v1 | No in v1 |

Keep the following operations distinct:

- `exec` operates on the existing sandbox instance. No automatic reset or retry after an unknown outcome. Stateful semantics are documented per execution kind.
- `invoke` (future optional stateless convenience) allocates or resets an isolated clean instance for a bounded function call. It may use a separate pool and must have explicit semantics. Do not conflate this with stateful exec.
- `pause` keeps a local process or runtime resource allocated without guest execution, if supported. `hibernate` commits a qualified durable checkpoint and releases compute; it is not an in-memory reset. Do not expose pause and hibernate as equivalent.
- `clone` creates a new sandbox identity and ownership lease from an eligible immutable template or authorized checkpoint. It never shares writable memory/volume ownership with the source.
- `stop` releases compute; storage retention follows the documented durability class. `delete` is terminal desired intent with asynchronous cleanup and retention semantics.

For version 1, make unsupported operations return a stable typed error. Feature discovery returns both available and requested capabilities, the selected template revision/backend, and reasons for any unsupported capability. It must not silently change requested guarantees to make an operation succeed.

## 37.6 Benchmark workbook and production qualification criteria

### A. Record the benchmark environment and measurement boundaries

Create `docs/benchmarks/reference-host.md` with CPU model/microcode, core count, NUMA topology, memory, storage, filesystem, host kernel/KVM, cgroup settings, virtualization environment (bare metal vs nested), runtime and guest versions/digests, image size, workload, runner pool configuration and test harness commit. Pin the host image. Use representative host sizes, not only the fastest available machine. For cloud comparisons, document instance type and region; do not conflate client WAN RTT with node-local time.

For every sample, record durations with a host monotonic clock. Do not subtract wall-clock timestamps from different machines. Trace spans allow component attribution; a separate client stopwatch measures full request-to-first-success.

| Metric name (conceptual) | Start | End | Key conditions |
|---|---|---|---|
| `activation_backend_ms` | Adapter begins create/restore | Runtime instance internally available | Excludes artifact downloads unless explicitly tagged. |
| `activation_node_ready_ms` | Node accepts authorized activation | Guest-ready probe and required capabilities complete | Includes runner acquisition, setup and first readiness probe. |
| `create_api_to_ready_ms` | Client sends create request | Client observes successful Ready operation | Includes queue, policy, auth, persistence, placement, response and polling/event transport. |
| `first_useful_exec_ms` | Client begins creation or explicit resume | First meaningful guest result received | Report separately for tiny echo and initialized interpreter workload; label exact scope. |
| `exec_dispatch_overhead_ms` | Edge accepts authorized exec | Runner dispatches guest call | No user-code runtime; separate client RTT and transport. |
| `checkpoint_commit_ms` | Quiesce begins | Verified durable checkpoint published | Includes quiesce, serialization, encryption, upload and manifest commit; cannot be replaced with memory rewind timing. |
| `hibernate_resume_ms` | Authorized resume starts | Restored guest reaches Ready | Distinguish local cache vs remote object fetch and cold page faults. |
| `sandbox_retained_bytes` | Stable state | Measured host memory/PSS and storage | Include runner/VMM, guest pages, page tables, cache attribution and brokers; avoid double counting shared pages. |

### B. Sample and load matrix

Run at least these cases; adjust the sample size and duration in the benchmark ADR and report all actual counts. Do not silently discard outliers or errors. CI smoke runs are not the release qualification run.

1. Cold start with no cached artifact and empty runner pool: report download size/time, verification, runner startup, runtime boot and guest initialization. Repeat enough times to measure variability; reset only the cache under test, never disrupt shared production state.
2. Cached artifact but cold process: local disk resident file, new runner, no warmed interpreter; separate disk/page-cache effect.
3. Warm runner and tenant-empty snapshot with resident pages: independent new instance, fresh identity, readiness check; record pool misses and template cache misses.
4. Explicit in-process rewind: same runner and runtime instance; label it reset, not create. Compare to independent clone. Test CPython imports and JS initialization independently.
5. Durable tenant checkpoint restore: terminate source runner, restore in new runner on same host, then compatible different host; verify persisted state and reconnect behavior. Separate local and remote artifact classes.
6. Steady-state one-shot and persistent exec: small echo, Python arithmetic/import, JSON transform, 1 MiB file processing, host-tool call, Node script and Linux shell. Include browser only in qualified Linux templates.
7. Concurrency levels 1, 8, 32, 128 and saturation relative to node capacity. Test single tenant and mixed tenants. Record CPU/memory/PSS, CPU steal, pressure stall, I/O and queue waits.
8. Burst and soak: controlled bursts then at least one sustained representative multi-hour run; measure memory/resource leaks, cleanup time, admission rejections, queue lengths, p50/p95/p99 and error distribution.
9. Fault injection: node/runner crash, expired lease, corrupt artifact, object store unavailable, saturated pool, slow client, DNS timeout. Record expected and unexpected failures separately from latency. Verify recovery and no unauthorized or duplicate effect.

For hot-path tests use sufficiently large independent sample sets (for example 10,000 or more successful observations where feasible, plus all failures), multiple runs, recorded warm-up policy, and confidence intervals or run-to-run variation. Report p99 only when sample size supports it. For slow cold/remote cases report counts and percentiles supported by the actual sample size. Include error count and rejection count with each histogram, and avoid coordinated omission with open-loop offered load where appropriate.

### C. Enforce performance by evidence, not optimism

Targets in Section 4 are initial engineering budgets. Establish real baselines at PR 16 (Flash), PR 42 (Explore) and PR 44 (experimental Light). A release fails if it materially regresses the agreed baseline (for example more than 10% p95 or p99 beyond observed run-to-run variation, with a predefined absolute floor); agree the exact threshold in the benchmark ADR before using it as a gate. A necessary security patch can override a performance gate only with explicit approval, measured impact, incident context and follow-up remediation, never by disabling isolation. If a target is unreachable on the pinned runtime, publish actual numbers and revise the target or backend eligibility. Never weaken correctness to reach an advertised millisecond figure.

### D. Minimal capacity model

Before allowing multiple tenants, calculate safe admission against actual overhead:

```text
admissible_memory = host_physical_memory
                  - reserved_host_and_services
                  - safety_headroom

reserved_per_sandbox = guest_limit + measured_runner_and_vmm_overhead
                    + broker_buffers + worst_case_private_dirty_pages

memory_slots = floor(admissible_memory / reserved_per_sandbox)
capacity = min(memory_slots, cpu_slots, fd_slots, disk_slots, network_slots)
```

This is a conservative planning estimate, not a substitute for cgroups and live accounting. Account for snapshot CoW dirty-page amplification and shared immutable cache separately; do not assume every guest stays on shared pages. No hard memory oversubscription for the first production release. Warm-pool creation uses only unreserved headroom and stops under pressure. Admission must return a typed resource-exhausted response when capacity is unavailable rather than spinning or accepting a request that cannot be honored.

## 37.7 Adding future parts safely — reusable extension worksheet

Every extension gets a small design issue and, for a new boundary, an ADR. Do not add an extension by importing VMM-specific types into public SDKs or by making the domain depend on a new infrastructure library.

### New runtime

1. State its workload contract and reason it improves latency, compatibility, cost, security or placement. Include alternatives and what it does not support.
2. Add a runtime adapter behind an existing port; add a new capability only if it has observable user-facing semantics. Default it false in existing backends. Pin upstream artifacts and record version/license/security evidence.
3. Register it disabled by default; use a dedicated test pool and immutable qualified template revision. Keep resource/lease/fence and broker rules intact.
4. Run base conformance, advertised capability suites, negative unsupported tests, fuzz/security tests, independent compatibility and benchmark cases. Verify upgrade/rollback and snapshot versions.
5. Enable it first for authorized preview projects. `auto` may select it only when equivalence is demonstrated and capability gates pass; do not reroute an existing stateful sandbox across backends.

### New product resource (e.g., batch job, MCP server, agent session)

1. Define ownership, tenant boundary, API resource, operation/state machine, idempotency, cancellation and retention. It references sandbox/template IDs; it does not own the VMM or bypass placement.
2. Add versioned schema and additive migration; implement application port and infrastructure adapter. Do not introduce a new service until privilege, scaling or availability demands it.
3. Define behavior under control outage, node loss, expired lease and duplicate requests. Use existing operation, routing and usage primitives where their semantics fit.
4. Add policy capabilities, quotas, telemetry, audit, billing units if required, SDK compatibility, security review and rollout gate. A new resource cannot silently grant new host access.
5. Feature-flag, canary, verify existing user workloads, document deprecation and rollback.

### New storage, networking or identity provider

1. Preserve the existing durability, access-control, consistency and cancellation contract. If stronger guarantees are offered, model them as a new explicit class rather than silently changing an old class.
2. Implement through the owning port; add contract tests against both old and new implementation. Do not write directly to another subsystem's database tables.
3. For migration use dual-read/write only with explicit reconciliation and idempotent backfill; validate authority cutover and retention. Never leave two independent writers authoritative.
4. Verify failure injection, revocation, resource budgets, telemetry and rollback. Start on a restricted cohort; keep prior readers and old artifact/key access until rollback expires.

### Example future extension map

| Feature | Owner/boundary | Integration contract | Explicit new gate |
|---|---|---|---|
| Desktop/browser sandbox | Linux runtime + template builder; optional browser-specific adapter | Qualified template, process/PTY/preview capabilities, later remote-display stream | Browser sandboxing and resource/egress tests; secure remote-display auth, no implicit host access. |
| Hosted MCP tools | New control application resource, tool broker | Scoped tool schema and sandbox execution capability | Tenant-scoped credentials, schema validation, tool deadlines, audit and egress controls. |
| Durable agents/workflows | Application layer above sandboxes | Agent session references sandbox lineage and operation IDs | Checkpoint/replay, user-level external effect idempotency, task cancellation and retention. |
| Batch jobs | Application scheduling above placement | Immutable template, bounded concurrency, task operation | Fairness, retry policy, cost bounds, no duplicate unsafe effects. |
| GPU or ARM64 | Separate qualified node pool and runtime/template adapter | Explicit architecture, accelerator requirements and compatibility domain | Device isolation, driver/kernel provenance, admission, hardware conformance and density benchmarks. |
| Confidential compute | Runtime + attestation + KMS release policy | Security class and signed evidence | Independent attestation validation, tenant-bound key release, threat model and performance. |
| Customer-managed nodes | Enrollment/control-plane and restricted node trust class | Separate placement class and scope | Explicit trust model, identity rotation, artifact/secret authorization and failure isolation. |

## 37.8 Standard PR evidence and stop conditions

Copy this template into `.github/pull_request_template.md` during PR 3:

```markdown
### Work package
- Milestone / PR number:
- User-visible behavior and explicit non-goals:
- Files changed and owning modules:
- Existing behavior preserved:

### Contracts and security
- API/protobuf/guest ABI/snapshot/database change:
- Resource bounds, tenant scope, lease/fence and cancellation impact:
- New external dependency, version, checksum, license and threat-model review:
- Feature flag and default:

### Verification
- [ ] Format, lint, unit tests, dependency and secret scans pass.
- [ ] Contract and applicable runtime/capability tests pass.
- [ ] Negative/security and fault tests pass or feature remains disabled.
- [ ] Benchmark comparison with actual hardware and sample count, if applicable.
- [ ] Clean-checkout instructions and generated-code checks updated.
- Actual commands and results:
- Missing environment/hardware and blocked gates:

### Migration and rollout
- Expand/backfill/contract or compatibility plan:
- Canary, rollback and data recovery steps:
- Operational metrics, alerts and runbook:
- Documentation/status/ADR updates:
```

Stop merging and disable the affected feature if any of these conditions is observed: tenant data access outside scope; ability to execute on the host; bypass of policy or resource limits; unbounded queue/buffer; stale writer accepted by storage; lost acknowledged durable commit; leaked credentials; unverified snapshot executable; unreconciled duplicate effect; inability to terminate a runner; released API contract unintentionally changed. Treat performance regressions as a separate gate, not a reason to weaken a security stop condition.

## 37.9 Implementation status

Checkmarks in section 32 identify verified development work. Work package 1
still needs repository protection and owner review. Package 3 supplies CI,
but enforcement on main is a separate hosting setting. The status here does
not mark a production gate as passed.

- [x] Reproducible Rust build, local commands, CI, dependency policy and development checksums.
- [x] Typed resources, pure lifecycle transitions and deterministic runtime conformance.
- [x] Generated v1 inputs, authenticated local API, scoped pagination, idempotency and concurrency tests.
- [x] Bounded protocol, peer identity, message correlation and stale-command checks.
- [x] Linux fixture processes, watchdog, recovery journal, crash and repeated teardown tests.
- [x] Packages 11–12. Fixed Linux runner isolation, enforcement, fenced activation, crash cleanup and restart recovery.
- [x] Package 13. Pinned Orion Flash qualification build, negative device check, real KVM guest calls and return to the development model.
- [x] Packages 14–16. Qualified fixed Flash guest, API, isolated runner, in-memory template reuse, fault handling and measured node-local regression limits.
- [x] Packages 17–21. Signed policy enforcement, private files, restricted HTTPS, typed tools, development secrets and persistent exposure barriers.
- [x] Opt-in Flash v2. Metered Wasm and authenticated same-host VM recovery across worker and broker replacement.
- [x] Milestone 4.1 development host. Pinned ARM64 image, signed Mac host, portable API tests, refusal without virtualization and shared Linux VM checks.
- [x] Milestone 4.1 acceptance. [Physical Apple M3 results](docs/benchmarks/flash-apple.md) and [reproduction instructions](docs/compatibility/flash-apple.md).
- [x] Milestone 5 package 22. Signed checkpoint metadata, scoped local object storage and verified cache fills. Run `just test-snapshot`.
- [x] Milestone 5 package 23. [Encrypted publication and one-use recovery](docs/development/implementation-status.md#milestone-5-handoff) on same-host Linux Flash v2.
- [x] Milestone 6 package 24. [PostgreSQL schema and scoped repositories](docs/adr/0017-postgres-metadata-authority.md). Run `just test-postgres`.
- [x] Milestone 6 package 25. [Retry contracts](tests/contract/idempotency/postgres.rs) and [deduplicated local delivery](tests/integration/postgres/delivery.rs). Run `just test-postgres`.
- [x] Milestone 6 package 26. [Placement decisions](crates/orion-placement/src) and [fenced ownership](crates/orion-store/src/leases.rs). Run `just test-postgres`.
- [x] Milestone 6 package 27. [Registration](crates/orion-store/src/nodes.rs), [reconciliation](services/orion-control/src/wiring/reconcile.rs) and [node journal](services/orion-node/src/activation/journal.rs). Run `just test-postgres`.
- [x] Milestone 6 follow-up. [Scoped PostgreSQL pages](tests/integration/postgres/pages.rs), [HTTP crash and outage recovery](tests/contract/postgres_http_test.py) and [signed withdrawal](tests/chaos/control-restart/stop.rs). Run `just dev-postgres` for the temporary model.
- [x] Milestone 6 exit checks for the [private PostgreSQL and KVM deployment](docs/development/implementation-status.md#milestone-6-handoff) at `d48f76d`. The HTTP API still models lifecycle operations.
- [x] Milestone 7 package 28. [Scoped execution grants and offline routing](docs/adr/0019-short-lived-route-tokens.md). Run `just test-postgres` and `just benchmark-edge`.
- [x] Milestone 7 package 29. [Ordered reconnect and edge replacement](docs/development/implementation-status.md#milestone-7-handoff) on a live managed VM. Run `just test-edge` and the disposable Linux workflow.
- [x] Private routing follow-up. Verify two TLS hops, encrypted terminal replay and [native Mac HTTP](docs/development/implementation-status.md#private-routing-and-native-http). Run `just test-mac-http`, `just test-edge`, `just production-check` and both isolated Linux jobs.
- [ ] Public production serving requires the G5 evidence in section 37.4, including independent review and operational signoff.
- [x] Milestone 8 packages 30–31. [Signed revisions](docs/adr/0021-immutable-template-revisions.md) and [bounded offline OCI inspection](docs/adr/0020-oci-ingestion-and-orion-manifest.md). Run `just test-image`.
- [x] Milestone 8 packages 32–33. [Private Flash bundle, activation and retention](docs/development/implementation-status.md#milestone-8-handoff). Run `just test-postgres`, `just production-check` and the isolated Linux jobs.
- [ ] Experimental Light artifacts and production trust remain unqualified. Keep arbitrary image admission disabled.
- [ ] Next, Milestone 9 package 34. Define volume classes and single-writer leases with fencing before attachment.
- [ ] Main branch protection, production key management and distribution license decision.
- [ ] General Linux execution, production database failover, portable recovery, production isolation and performance qualification.

See [implementation status and test commands](docs/development/implementation-status.md)
and the [local API](docs/development/local-api.md). The modeled service is
for development only. All milestones beyond the verified scope remain open.
