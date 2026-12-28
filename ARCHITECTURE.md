# Orion architecture

The only HTTP process is a development build of `orion-control`. Its release
build reports a version and cannot start a server. There is no public service.

1. The loopback listener bounds connection count, lifetime, headers and body.
   One configured development actor is scoped to one project. Health checks
   reveal only whether the development service is alive and ready.
2. Generated request structs translate to domain types. Registration admits
   only `auto` with the immutable `dev.v1` fixture and supported capabilities.
3. One in-memory writer owns scoped resources, operation history, retry keys
   and the outbox. Requests return a pollable operation after admission.
4. The reconciler applies the pure state machine and calls a synchronous model.
   This HTTP path runs no real guest. No data path handles customer commands, secrets, files
   or external traffic. All records vanish on restart.

| Backend | Availability |
| --- | --- |
| Development model | Explicit debug feature, loopback only |
| Orion Flash | [Fixed KVM guest in CI](docs/compatibility/flash-function.md), no application admission |
| Orion Light | Disabled pending explicit template qualification |
| Orion Explore | Disabled pending full Linux isolation tests |

See the [decisions](docs/adr/), [API](docs/development/local-api.md)
and [status](docs/development/implementation-status.md).

## Linux process harness

A separate development command starts `orion-node` and disposable
`orion-runner` processes. The node keeps one empty spare and gives each
activation a dedicated process. A private journal records the lease and
process identity before dispatch. The runner clears ambient configuration,
limits open descriptors and file output, and enforces the lease deadline.
The control API still uses the in-process model. The [isolated profile](docs/security/node-hardening.md) uses two fixed,
single-use service instances with separate UIDs, namespaces and cgroups.
Only fixed fixtures enter this path. Production admission remains disabled.
See the [protocol](docs/architecture/node-runner.md).
