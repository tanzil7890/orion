# Orion

Orion is a Rust project for low-latency, isolated compute for agents. Development starts with a local model of the sandbox lifecycle. Hardware isolation, real workload execution and performance qualification are separate release gates.

This repository is in early development. Do not use it to run untrusted workloads or store customer data.

## Run the lifecycle tests

Install [development prerequisites](docs/development/local-development.md),
including Rust, just, Buf and Python. Run these from a clean checkout.

```bash
just bootstrap
just check
```

For a quick live demonstration use `just test-contract`. This starts short-lived
servers on loopback and exercises the modeled API with generated credentials.
The [local API guide](docs/development/local-api.md) includes an interactive
client example. The model cannot execute user code and loses state on exit.

## Development

- [Implementation tracker](docs/development/implementation-status.md)
- [Architecture](ARCHITECTURE.md) and [lifecycle](docs/api/lifecycle.md)
- [API contract](api/openapi/orion-control-v1.yaml)
- [Engineering handbook](ORION_BRANDED_IMPLEMENTATION_PLAN.md)
- [Contributing](CONTRIBUTING.md) and [security](SECURITY.md)

## Apple Silicon development

On a physical Apple Silicon Mac with Xcode tools, native Python 3.11+ and
rustup, start in a trusted checkout. The [Mac guide](docs/compatibility/flash-apple.md)
includes prerequisites and a small Wasm example.

```bash
python3 tools/mac.py setup
export PATH="$PWD/.orion/bin:$PATH"
just setup-mac
just doctor-mac
just flash-mac
```

Use `just flash-mac-run target/double.wasm 21` after creating the example.
`just test-mac` runs workspace and physical guest tests. `just benchmark-mac`
measures disposable VMs. See the [M3 measurements](docs/benchmarks/flash-apple.md).
Run `just test-mac-http` to exercise authenticated HTTP calls in fresh VMs.
Use [the local credentials and curl example](docs/compatibility/flash-apple.md#4-run-the-native-loopback-http-api)
with `just flash-mac-serve` for trusted Wasm fixtures. The separate
`just dev-mac` service models lifecycle requests. Stop either with Ctrl+C.
Linux CI covers the authenticated Flash service, brokers and kernel isolation.

## Linux runner development

On a non-root Linux account with local Unix socket support, `just test-runner`
starts disposable fixture processes and verifies cleanup. This is separate
from the HTTP model. The [Linux qualification guide](docs/security/node-hardening.md)
explains the separate service and fault tests on disposable GitHub runners.
Public serving remains disabled.

## Orion Flash

The [Flash guide](docs/compatibility/flash-function.md) shows how an authenticated
loopback request reaches an isolated KVM runner in the development build.
Choose `flash.v1` for the original functions or opt into
[Flash v2](docs/security/capability-model.md) for metered customer WebAssembly,
private files, pinned HTTPS, typed tools, a development signer and same-host
hibernate and resume. Both profiles support cancellation and deletion. See the
[measured component baseline](docs/benchmarks/flash-baseline.md) for timing
boundaries and the [qualification decision](docs/adr/0010-flash-qualification.md)
for the isolation and recovery model. Ordinary development still works without
KVM. The release binary has no Flash serving mode.

## Images and warm templates

Run `just test-image` for the portable image and template checks and
`just test-postgres` for publication, revocation and retention. Try the
[offline metadata inspector](docs/architecture/image-pipeline.md) with
a public fixture. The [private Linux workflow](docs/development/ci.md#image-qualification)
rebuilds the pinned Flash v2 guest offline and checks a signed, tenant-empty
template in KVM. The [catalog](docs/development/local-development.md#images-and-templates)
is opt-in. Ordinary sandbox creation cannot launch a catalog revision.
OCI inspection reads a staged layout without executing its contents.
See the [supply chain limits](docs/security/supply-chain.md).

## Control metadata development

Run `just test-postgres` to test tenant-scoped transactions, migrations,
concurrent lifecycle requests, durable retries and recovery after a process
exits before responding or acknowledging delivery. The suite also races
projects for the last available node capacity and checks expiry and
reassignment of [database leases](docs/architecture/control-plane.md#regional-placement).
[Signed activation](docs/architecture/control-plane.md#signed-node-activation)
adds one-use heartbeat challenges, fenced commands and recovery after
a lost receipt. The tests use a private PostgreSQL 16 cluster and a
bounded child process that runs no guest code. See [setup](docs/development/local-development.md#postgresql-16)
and the [repository contract](docs/architecture/control-plane.md).
Use `just dev-postgres` for a temporary PostgreSQL-backed HTTP lifecycle
model. It supports durable request keys, version checks and scoped pagination.
Stopping the demo removes its private cluster. For a retained database see
[the development guide](docs/development/local-development.md#postgresql-http-model).
`just dev-mac` keeps the original in-memory behavior. Neither model runs a VM.
The isolated Linux workflow exercises [managed Flash](docs/adr/0030-managed-flash-leases.md)
with real KVM workers. Its [private recovery test](tests/conformance/runtime/flash/recovery.py)
drives signed lifecycle commands from PostgreSQL and checks
[same-node checkpoint handoff](docs/adr/0032-managed-checkpoint-handoff.md).
Production serving remains disabled.

## Snapshot storage development

Run `just test-snapshot` on macOS or Linux to test signed manifests, private
local storage, interrupted transfers, cache fills, pins and eviction.
Use the [offline inspector](docs/architecture/snapshot-format-v1.md)
to verify the example envelope. The [Linux development broker](docs/adr/0016-one-use-encrypted-checkpoints.md)
integrates these objects with one-use same-host recovery. Run
`just benchmark-snapshot` to time verified artifact loading and decryption
on synthetic data. The Mac command still uses in-memory rewind.

## Regional edge development

Run `just test-edge` for signed routes, bounded streaming, reconnect and
the [Python](sdk/python/README.md) and [TypeScript](sdk/typescript/README.md)
preview clients. Install OpenSSL, Python 3.11+ with TLS 1.3 and Node 22.17+.
Run `just test-postgres` for issuance and `just benchmark-edge` for
offline verification and cached dispatch costs. The
[private Linux edge](docs/architecture/data-plane-routing.md) forwards
to a managed Flash VM over protected Unix sockets or two private,
mutually authenticated TLS connections. The disposable KVM test
recovers completed output from encrypted local storage and resumes
on a second Linux kernel while the database is down. The worker stays
on the original node. Public serving and fleet failover remain disabled.
See [how to drain and reconnect](docs/operations/edge-drain.md).
