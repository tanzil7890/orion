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

## Linux runner development

On a non-root Linux account with local Unix socket support, `just test-runner`
starts disposable fixture processes and verifies cleanup. This is separate
from the HTTP model. The [Linux qualification guide](docs/security/node-hardening.md)
explains the separate service and fault tests on disposable GitHub runners.
The public control path cannot execute guest code.

## Orion Flash

The [Flash qualification guide](docs/compatibility/flash-function.md) covers
the pinned KVM-only probe, its fixed echo guest, state retention and rewind.
Run `cargo test --locked -p orion-runtime-flash` for the local checks.
The hardware job is isolated from the HTTP service and the ordinary node.
