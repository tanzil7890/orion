# Development environment

Use Git, a native C linker, rustup with Rust 1.93.1, rustfmt and Clippy,
just 1.40.0, Python 3.11+ and Buf 1.50.0. From the repository root run `just bootstrap` and `just check`.
The Linux broker tests also use pkg-config, libcurl with TLS support and
the system development headers for OpenSSL.
The doctor reports presence of prerequisites without modifying the host.
Run `cargo run --locked -p orion-control -- --version` for the version.
No database, cloud account, KVM or daemon is required.

Run `just generate` after modifying the HTTP schema, internal descriptors or
dependencies. Commit updated generated requests and inventory. `just check`
runs formatting, lint, all development features, tests, docs and drift checks.
`just production-check` verifies release feature exclusion. See [CI](ci.md)
for the separate network-dependent security gate. On Linux the additional
process tests use nonprivileged development hosts.

## PostgreSQL 16

`just test-postgres` and `just dev-postgres` need PostgreSQL server tools. On Apple Silicon
install them if missing with `/opt/homebrew/bin/brew install postgresql@16`.
On Ubuntu 24.04 the package is `postgresql-16`. Run the suite as an
unprivileged user. No system service or existing database is required.

```bash
export PATH="$PWD/.orion/bin:$PATH"
just test-postgres
```

The launcher selects `/opt/homebrew/opt/postgresql@16/bin` on the Mac and
`/usr/lib/postgresql/16/bin` on Linux. If your tools are elsewhere, set
`ORION_PG_BINDIR` to the absolute directory containing matching `initdb`,
`postgres`, `psql` and `pg_isready` binaries. A client-only installation lacks
the server. The cluster uses a private temporary Unix socket and peer
authentication. Avoid running it under sudo. See the
[store contract and failure cases](../architecture/control-plane.md).
The command runs the store, placement and dispatcher tests, a compatibility
check for stored request hashes and the live database suite. Run
`cargo test --locked -p orion-placement` for the pure admission and ranking
tests alone. [Regional placement](../architecture/control-plane.md#regional-placement)
uses approved inventory fixtures. The launcher then runs the
[signed activation checks](../architecture/control-plane.md#signed-node-activation)
in the same private cluster. Allow at least 20 seconds for real expiry
and safe reclamation. The tests deliberately interrupt processes. They
use temporary keys, protected socket pairs and an independently expiring
child process. No guest code runs in that process.

### PostgreSQL HTTP model

To start a private demo, run these commands from the checkout.

```bash
export PATH="$PWD/.orion/bin:$PATH"
export ORION__CONTROL__TOKEN="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
just dev-postgres
```

The launcher prints the disposable project ID and binds to loopback.
Use `GET /health/ready` to check for `postgres-model`. Use the same bearer
token for the v1 API. Replace the project ID in the existing HTTP examples
with the printed ID. The `dev.v1` template models lifecycle metadata only.
Ctrl+C stops the service and deletes this temporary database. Use
`just test-postgres` to verify recovery across real service restarts.

For a retained development database, first provision a dedicated project,
the [reviewed schema and limited service grants](../architecture/control-plane.md#repository-contract).
Use PostgreSQL 16 on a private mode-0700 Unix socket directory with peer
authentication. The owner must apply migrations through 8 and grant the cursor
columns listed in [the fixture](../../tests/integration/postgres/fixture.rs).
Do not run the HTTP binary as the database owner. Set the token as above
and export the following variables using the provisioned values.

```bash
export ORION__ENVIRONMENT=development ORION__CONTROL__RUNTIME=postgres-model
export ORION__CONTROL__ORG_ID="${ORG_ID:?set the stable org ID}"
export ORION__CONTROL__PROJECT_ID="${PROJECT_ID:?set the stable project ID}"
export ORION__CONTROL__DB_SOCKET="${PG_SOCKET_DIR:?set the private socket directory}"
export ORION__CONTROL__DB_NAME="${PG_DATABASE:?set the database name}"
export ORION__CONTROL__DB_USER="${PG_SERVICE_ROLE:?set the restricted role}"
cargo run --locked -p orion-control --features dev-postgres -- serve
```

The default port is 8080. Set `ORION__CONTROL__LISTEN_ADDR=127.0.0.1:0`
for a free port. Restart with the same database and scope. Preserve
idempotency keys and If-Match across retries. Each continuation is bound
to the caller and page size for five minutes. On a 503 check readiness,
socket ownership and login rights. Follow [the outage procedure](../operations/database-failover.md).
Use a fresh shell for other modes so stale database settings cannot
select a different authority.

For a quick node check without a database run
`cargo test --locked -p orion-node --lib --features dev-reconcile`.
Run `just production-check` to verify the release exclusions.
For corrupt journals, missed reports and expired callbacks, follow
[the recovery procedure](../architecture/control-plane.md#drive-recovery).
The loopback API retains its process-local state.

## Images and templates

Use Python 3.11+, the workspace toolchain, and the PostgreSQL 16 tools above.
Run one database suite at a time on a disk with limited free space.
The disposable cluster holds the databases for all its test cases until exit.

```bash
just test-image
just test-postgres
just production-check
```

Follow the [offline inspector demo](../architecture/image-pipeline.md)
to verify a signed metadata fixture. The fixture cannot activate a guest.
The PostgreSQL suite exercises the [HTTP contract](../../tests/contract/catalog_http.py)
with isolated keys. The disposable [Linux qualification](ci.md#image-qualification)
supplies a real signed bundle and exercises activation under a pin.

To enable metadata operations in the temporary HTTP model, start with the
token from the PostgreSQL instructions. Supply the independently trusted
Ed25519 **public** key as 64 lowercase hex characters without whitespace.
Never trust a key supplied with an upload or enroll the example test key.

```bash
ORION__CONTROL__CATALOG_KEY="${CATALOG_PUBLIC_HEX:?set the trusted public key}" just dev-postgres
```

The temporary project and organization change each time. For a build
issued to a stable scope, use the retained database instructions with
the publisher grants and matching scope. Supply the public key to
`serve`. A missing key disables these routes. A mismatched database
role prevents startup.

Use the authenticated prefix `/v1/projects/{project_id}` and a fresh
`Idempotency-Key` for each mutation. Preserve the same request and key
when retrying. Send nonempty bodies as `application/json`.

1. Send the original signed JSON bytes with `POST /images:build`. This
   imports a reviewed build without fetching an image or executing a
   command. Reformatting the JSON invalidates the canonical encoding.
2. Submit `{"revision":"sha256:…"}` to `POST /templates` with the exact
   revision from step 1. Save the draft response ETag.
3. Send an empty POST to `/templates/{revision}:test`, then
   `/templates/{revision}:publish`, each with the latest quoted ETag
   in `If-Match`. A stale version returns 412. Read current metadata at
   `GET /templates/{revision}` before deciding whether to retry.
4. List `GET /images` or `GET /templates`. Use `:deprecate` or `:revoke`
   with a current ETag to withdraw new admission. Revocation is final.

For a retained database use a separate shell with only
`ORION__ENVIRONMENT=development` and the five scope and database variables
above, using a dedicated retention login. Run
`cargo run --locked -p orion-control --features dev-postgres -- collect-templates`.
This command refuses HTTP credentials and publisher grants. It clears only
unpinned revoked envelopes. See [retention and rollback](../adr/0037-development-template-catalog.md).

## Snapshot metadata and storage

Run `just test-snapshot` on Linux or macOS. The tests create private temporary
partitions, exercise recovery after an interrupted transfer and remove the
fixtures on exit. Use [the inspector example](../architecture/snapshot-format-v1.md#reproduce-the-contract)
to verify signed metadata offline. The [corruption procedure](../operations/snapshot-corruption.md)
explains quota errors, quarantine and safe recovery. Use
`just benchmark-snapshot` for the optimized cache measurement and
`just benchmark-snapshot-commit` for one-use storage in the development
build. The optional `just benchmark-snapshot-remote` needs curl and HTTPS
access to the pinned public Orion fixture. See [methodology and timings](../benchmarks/snapshot-restore.md).
[Brokered hibernate and resume](../security/capability-model.md#hibernate-resume-and-delete)
require the qualified Linux host. The Mac launcher has no persistent storage.

## Apple Silicon

Follow the [Mac guide](../compatibility/flash-apple.md) for native Python,
Xcode and rustup. From a trusted checkout, `python3 tools/mac.py setup` works
without just. Run `export PATH="$PWD/.orion/bin:$PATH"` in this shell to
select the checkout's tools. Run `just setup-mac` to recheck and bootstrap.
The workspace keeps Rust 1.93.1. Flash uses 1.95.0 and a separate target tree.
The Linux network broker's libcurl and OpenSSL dependencies stay on Linux.

| Command | Purpose |
| --- | --- |
| `just doctor-mac` | Check native tools and hardware availability without installing anything |
| `just dev-mac` | Run the in-memory HTTP model on loopback until Ctrl+C |
| `just test-contract` | Exercise short-lived authenticated model servers |
| `just flash-mac-serve` | Serve trusted Wasm over [authenticated loopback HTTP](../compatibility/flash-apple.md#4-run-the-native-loopback-http-api) with a new VM per request |
| `just test-mac-http` | Check HTTP admission, guest results, failure responses and shutdown on hardware |
| `just flash-mac-build` | Validate the image and test, build and sign the host |
| `just flash-mac` | Run two real VM lifetimes with in-memory rewind |
| `just flash-mac-run target/double.wasm 21` | Run the guide's example in a fresh VM |
| `just test-mac` | Run the workspace checks, production exclusion, hardware verification and custom module cases |
| `just benchmark-mac` | Measure 300 fresh processes, each with 100 warm Wasm calls |

The model defaults to `127.0.0.1:8080` and generates a private token when
none is set. Check readiness with `curl -fsS http://127.0.0.1:8080/health/ready`.
For authenticated clients use the exports in the [local API guide](local-api.md)
before starting the server. The model forgets all data on exit. Linux
qualification runs separately in [CI](ci.md).

## Regional edge

Use the workspace Rust toolchain, the OpenSSL CLI for ephemeral test
certificates, Python 3.11+ with TLS 1.3 and ALPN, and Node 22.17+ with
TypeScript stripping. Check with `openssl version` and
`python3 -c 'import ssl; assert ssl.HAS_TLSv1_3 and ssl.HAS_ALPN'`.
Older system Python builds may only run the unsupported-capability case.
Use native Python as in the [Mac setup](../compatibility/flash-apple.md).
The preview clients use standard libraries only.
On a Mac with Homebrew and no compatible Node, run `brew install node@22`
and add `export PATH="$(brew --prefix node@22)/bin:$PATH"` in this shell.
From the repository root run

```bash
just test-edge
just test-postgres
just benchmark-edge
```

The first command exercises signatures, stream limits, interrupted calls
and both preview clients over private test sockets. It also covers
crash recovery, tamper rejection, separate TLS credentials and denial of
untrusted ingress. The second uses the
[local PostgreSQL setup](#postgresql-16) to test admission and withdrawal.
The last command times release builds without a worker. No guest runs in
these three checks.

Real execution uses the [isolated Linux job](ci.md#work-branch-checks).
Its supervisor starts a separate edge and private client, stops the
database and replaces the edge during a response. It exercises
a second kernel, private routing and encrypted replay. It owns all disposable
accounts, services and credentials. Do not run it on a workstation.
Neither `just dev-mac` nor `just dev-postgres` exposes the private edge.
For limits, denied requests or ambiguous outcomes see the
[routing guide](../architecture/data-plane-routing.md) and
[drain procedure](../operations/edge-drain.md).
