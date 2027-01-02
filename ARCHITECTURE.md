# Orion architecture

The lifecycle HTTP process is a development build of `orion-control`. Its release
build reports a version and cannot start a server. There is no public service.

1. The loopback listener bounds connection count, lifetime, headers and body.
   One configured development actor is scoped to one project. Health checks
   report liveness, readiness and the Flash spare count when enabled.
2. Generated request structs translate to domain types. Registration checks the template,
   profile and capabilities against the configured backend before scheduling.
3. One in-memory writer owns scoped resources, operation history, retry keys
   and the outbox. Requests return a pollable operation after admission.
4. The reconciler runs the model or the Flash supervisor on a blocking worker.
   In Flash mode execution bypasses the lifecycle store and looks up the active
   project lease. All control records vanish on restart.

| Backend | Availability |
| --- | --- |
| Development model | Explicit debug feature, loopback only |
| Orion Flash | [Fixed KVM guest](docs/compatibility/flash-function.md), opt-in qualification API only |
| Orion Light | Disabled pending explicit template qualification |
| Orion Explore | Disabled pending full Linux isolation tests |

The [Apple Silicon developer command](docs/compatibility/flash-apple.md)
runs outside the control process. One ad hoc signed ARM64 worker owns the
hardware VM, an embedded guest and process-local snapshots. Wasm runs in
the guest. The worker has no service credentials, broker or persistence
interface. The [Apple HTTP launcher](docs/adr/0033-private-apple-http.md)
accepts authenticated loopback calls for one project. It starts a new
worker for each trusted module. The separate `just dev-mac` lifecycle
service continues to use the development model.

See the [decisions](docs/adr/), [API](docs/development/local-api.md)
and [status](docs/development/implementation-status.md).

## Linux process harness

A separate development command starts `orion-node` and disposable
`orion-runner` processes. The node keeps one empty spare and gives each
activation a dedicated process. A private journal records the lease and
process identity before dispatch. The runner clears ambient configuration,
limits open descriptors and file output, and enforces the lease deadline.
The [isolated profile](docs/security/node-hardening.md) uses two fixed,
single-use service instances with separate UIDs, namespaces and cgroups.
Only fixed fixtures enter this path. Production admission remains disabled.
See the [protocol](docs/architecture/node-runner.md).


## Flash request path

The opt-in control process embeds the node supervisor. Two isolated service
instances connect to its private socket. Each registers a verified template,
accepts a single lease, then exits. A fresh service supplies the next spare.
The guest SDK lives only in that service. The model, the fixture harness and
Flash use separate service identities and protocols. See [ADR 0010](docs/adr/0010-flash-qualification.md).

## Control metadata repository

[The PostgreSQL adapter](docs/architecture/control-plane.md) stores scoped
sandbox metadata and pollable operations in transactions. It reuses the
same domain constructors, lifecycle reducer and fencing checks. The
PostgreSQL HTTP model and the private Linux qualification controller use
this adapter separately. In the [managed Flash lifecycle](docs/adr/0032-managed-checkpoint-handoff.md)
the controller sends signed commands to the leased node and accepts
signed receipts. The broker enforces storage ownership independently.
The node, runner and execution path have no PostgreSQL dependency.
[ADR 0017](docs/adr/0017-postgres-metadata-authority.md) describes authority,
migration and rollback.

## Snapshot storage boundary

`orion-artifacts` defines scoped streaming operations and typed descriptors.
`orion-cas` implements local origin and cache partitions. `orion-snapshot`
checks the signed manifest against independent capture metadata and uses
the store interface to pin all referenced objects. The standalone inspector
can read a manifest without loading guest bytes. The debug-only Linux
broker opts into local checkpoint storage and the development key provider.
The control process, node and worker never receive the vault root. Recovery
retains its one-use fence and exposure checks. See the
[format](docs/architecture/snapshot-format-v1.md) and
[storage decision](docs/adr/0015-content-addressed-local-cache.md).

## Private execution routing

The [regional edge](docs/architecture/data-plane-routing.md) verifies
short-lived signed exec grants, enforces quotas and forwards bounded frames
to the assigned node over authenticated Unix sockets. Only the controller
can obtain a new grant window from PostgreSQL. The node rechecks the
current lease and policy even for a replay. It owns the ordered stream
state so a replacement edge needs only a signed route and the client's
private cursor. [ADR 0019](docs/adr/0019-short-lived-route-tokens.md)
defines the Unix trust boundary.

The private network profile separates [client ingress](docs/adr/0036-private-edge-ingress.md)
and [node forwarding](docs/adr/0035-private-routing-transport.md) with
independent, pinned mutual TLS identities. Both paths reuse the same
gateway and node. The node can [journal completed output](docs/adr/0034-terminal-stream-recovery.md)
to its own encrypted store. Recovering a cursor grants no permission to
start or relocate a worker. Administrative commands remain local. All
three extra capabilities require explicit development configuration.

## Image pipeline

The [development builder](docs/architecture/image-pipeline.md) separates
offline OCI inspection from the pinned Flash guest build. The issuer
checks independently collected evidence and signs a scoped immutable
revision. The [catalog](docs/adr/0037-development-template-catalog.md)
stores publication and retention state. A separate qualification controller
holds a committed pin while the node verifies the signed metadata and
artifacts and streams the warm template to an isolated KVM unit. The
existing lifecycle and private routing services do not select templates
from this catalog. [Supply chain assumptions](docs/security/supply-chain.md)
limit this path to trusted development infrastructure.
