# Images and warm templates

The private Linux development profile admits one curated Flash v2 component.
It has two separate inputs. An offline OCI layout can supply inspection
metadata. Only the pinned Orion guest can supply executable bytes. No OCI
layer, image command, environment variable or tag flows into the Flash VM.
Public serving, arbitrary image conversion, Orion Light builds and production
signing remain disabled. The qualification supervisor builds separate
debug binaries with `dev-builder` for inspection and assembly, `dev-publish`
for issuance and `dev-template` for node admission. Release builds reject
these features.

## What a digest identifies

| Identity | Bytes covered | Consumer |
| --- | --- | --- |
| OCI manifest digest | Exact manifest blob in a staged layout | Offline inspection worker |
| Image ID | Pinned guest ELF | Catalog and node cache |
| Snapshot digest | One packed, initialized, tenant-empty template | Node cache and isolated VM loader |
| Template revision | Canonical JSON of the signed manifest, excluding the signature | Publisher, catalog, inspector and node |

The [manifest](../../crates/orion-image/src/manifest.rs) binds the organization,
project, name, sequence, guest source and lock pins, upstream identity,
component and snapshot descriptors, runtime policy and four report digests.
The only profile is `private-development` on Linux x86-64 with Flash adapter
0.20.0, ABI 2 and snapshot kind `tenant-empty-v1`. Default and maximum limits
both allow 1,000 millicores and 384 MiB, with only the script capability.
The [verifier](../../crates/orion-image/src/lib.rs) requires the exact encoding
and an Ed25519 signature over the domain `orion.private.flash.template.v1\0`
followed by the manifest. The caller supplies the expected scope and trusted
public key separately. A new snapshot or changed report produces a different
revision, even when the guest ELF is identical.

## Offline OCI inspection

The [isolated worker](../../deploy/images/builder/qualify.sh) receives a
read-only OCI Image Layout at `/inputs`. The [reader](../../crates/orion-image/src/registry.rs)
opens fixed children and SHA-256 blob names relative to directory handles.
It refuses links, special files, device changes, size mismatches and digest
drift. A tag must select exactly one manifest. Keep the returned digest to
read the original blob after a tag moves. Missing bytes stop inspection.
There is no registry client or fallback download.

The [inspector](../../crates/orion-image/src/oci.rs) checks Linux amd64 or
arm64, media types, ordered config diff IDs and layer hashes. Metadata files
are limited to 64 KiB. It accepts at most 16 raw or single-member gzip USTAR
layers, 16 MiB per stored layer, 32 MiB per expanded layer, 64 MiB expanded
overall and 4,096 entries. The [archive validator](../../crates/orion-image/src/unpack.rs)
also limits the expansion ratio and rejects traversal, links, devices,
whiteouts, privilege bits and conflicting paths. It examines records in
memory and returns digests, sizes, compression and entry counts. It never
extracts a filesystem. See [ADR 0020](../adr/0020-oci-ingestion-and-orion-manifest.md).

## Building and capturing Flash

1. The trusted [resolver](../../tests/conformance/runtime/flash/build.py)
   checks archive hashes, source revision, license, toolchain and dependency
   locks against `third_party/upstreams.lock` and
   `third_party/checksums/flash.sha256`. Rust 1.95.0 builds the guest for
   `x86_64-unknown-none` and embeds its verified ELF in the Linux KVM host.
2. A [second build](../../tests/integration/image-build/hermetic.sh) stages
   only the guest project, locked registry archives, sparse index records
   and [fixed recipe](../../deploy/images/flash-guests/build.sh). A transient
   systemd unit runs frozen Cargo with a clean environment, read-only
   compiler and linker inputs and temporary writable storage. The supervisor
   bounds stdout to detect an ELF over 1,536 KiB, compares the result byte
   for byte with the first build and checks the reviewed SHA-256. This
   reproduces the guest only. Resolution and advisory lookups run outside
   the offline unit.
3. Before starting the API or broker, the [Flash harness](../../tests/conformance/runtime/flash/run.sh)
   starts a separate KVM unit with the pinned host and no tenant input.
   [Capture](../../crates/orion-runtime-flash/qualification/warm.rs) requires
   initialized, unseeded guests to refuse counter and identity reads. It
   checks the ELF, then scans shared memory and scratch space for known
   credential and tenant markers before the SDK copies memory. A missing
   scan aborts capture. The packed bytes are checked again. Keeping secrets
   and tenant payloads out of this unit is essential. Marker matching
   cannot establish the absence of arbitrary secrets.
4. The loader checks that the first clone increments from zero, a second
   starts at zero, both receive fresh identities and the first retains its
   own state. The harness writes at most 48 MiB to
   `target/flash/warm.snapshot` and keeps an independent copy at
   `/run/orion-warm-reference/image` under a root-only directory. An altered
   stream must be refused before the loader runs.

## Evidence and signing

The [report collector](../../tests/integration/image-build/reports.py)
requires the expected checkout revision, clean tracked inputs, reviewed
lockfiles and digest-bound rebuild and capture logs. It creates four files
under `target/flash/`, each limited to 512 KiB.

| File | Evidence |
| --- | --- |
| `sbom.json` | CycloneDX 1.6 inventory and dependency edges for both locked Cargo graphs, checked against `third_party/checksums/flash-sbom.sha256` |
| `vulnerabilities.json` | Cargo-deny 0.22.3 targets, policy and lock hashes, zero errors and zero advisory warnings, plus other warning counts |
| `compatibility.json` | Rebuild and KVM checks bound to the ELF and captured snapshot digests |
| `provenance.json` | Checkout, source, upstream, compiler, adapter, host, guest, snapshot, locks and the other three reports |

The dependency audit covers the locked Cargo graphs. It does not scan the
runner OS or arbitrary OCI layer contents. The isolated
[builder](../../services/orion-builder/src/guest_artifact.rs) sees only
`guest.elf`, `warm.snapshot` and the four reports on its assembly mount.
It checks the evidence and emits an unsigned candidate. The separate
[publisher](../../services/orion-builder/src/publish.rs) reconstructs the
expected manifest from the supervisor's own files and compares the exact
bytes before generating a one-use Ed25519 key. It verifies the result,
creates `public.hex` and `template.json` with mode 0600 and prints the
revision. The private key stays in the publisher process. The signed
envelope is limited to 16 KiB.

Both the offline compiler and inspection worker run as unprivileged PID 1
in separate roots with private networking, IPC and devices, no capabilities,
resource limits and no checkout, signing key or KVM access. Only the VM
units get the KVM device. The supervisor, report collector, publisher and
node probe trust the same disposable runner account. That account can
invoke sudo. The root-owned reference protects the loader from unexpected
input within this harness. A compromised supervisor or host is outside this
boundary. See [ADR 0021](../adr/0021-immutable-template-revisions.md).

## Publication and activation

The optional PostgreSQL development API requires a configured
`ORION__CONTROL__CATALOG_KEY` and an authenticated project principal.
[Catalog routes](../../services/orion-control/src/transport/catalog.rs)
under `/v1/projects/{project_id}` accept a signed envelope at
`POST /images:build`. This registers metadata without launching a build.
`POST /templates` creates a draft from a built revision. The verbs
`:test`, `:publish`, `:deprecate` and `:revoke` on a revision change
catalog state. They require the current ETag in `If-Match`. All mutations
require an idempotency key. The testing state records promotion intent.
The actual compatibility evidence comes from the signed build.

The [store](../../crates/orion-store/src/catalog.rs) serializes changes by
project and rechecks signatures on promotion. Publication requires a
higher sequence than any previously published revision of that name and
deprecates its predecessor. A draft, testing, published or deprecated
revision can be revoked. Revocation is terminal. Forced row-level security
scopes reads and writes. The HTTP publisher and retention roles have
separate grants. The catalog keeps at most 64 revisions and 4,096 lifetime
pin records per project.

1. The [qualification controller](../../tests/integration/postgres/admission.rs)
   commits a [retention pin](../../crates/orion-store/src/catalog/retention.rs)
   for a published revision after verifying the retained envelope. It
   compares the bytes with the signed bundle and holds the pin through
   activation. The node receives the approved scope, revision and public
   key separately from the bundle. The controller clears the probe's
   environment and supplies no database connection details.
2. [Node admission](../../services/orion-node/src/template.rs) verifies
   scope, signature, revision and all report digests. It checks the guest
   and warm bytes even on cache hits, verifies the content read back and
   keeps both objects pinned during transfer. The probe uses a mode-0700
   project-partitioned cache at `target/flash/template-cache` with a
   two-object budget. A cache hit grants no authority to start a VM.
3. The [admission harness](../../tests/integration/image-build/admit.sh)
   checks wrong-revision refusal and cold and cached reads. It pipes only
   admitted bytes to `run.sh --admitted`. The isolated KVM process compares
   the complete stream against the read-only, root-owned mode-0440 reference
   before unpacking and exercising both clones. The supervisor removes
   the reference after successful activation.
4. Deprecation or revocation blocks new pins. An existing pin protects the
   stored envelope until release. Collection clears only unpinned revoked
   envelopes and preserves metadata, publication history and retry records.
   A lost holder needs reconciliation. Revocation alone neither purges
   cached artifacts nor stops an already running VM.

The controller coordinates this handoff in a private integration harness.
The node probe relies on the controller to check publication and pin
liveness. It has no independent catalog connection. The HTTP catalog does
not dispatch VMs. The guest and tenant-empty template use unencrypted CAS
media types. [Tenant checkpoints](../adr/0016-one-use-encrypted-checkpoints.md)
retain their separate encryption, lease and authorization rules.

## Inspect metadata locally

Run from the repository root in Bash or Zsh. The example creates a fresh
directory containing public test metadata. Its reproducible fixture key
must never be configured as a service trust root.

```sh
just test-image
mkdir -p target
demo=$(mktemp -d target/image-demo.XXXXXXXX)
read -r org project revision < <(
  cargo run --locked -q -p image-inspector --example image-fixture -- "$demo/fixture"
)
cargo run --locked -q -p image-inspector -- "$org" "$project" "$revision" \
  "$demo/fixture/public.hex" "$demo/fixture/template.json"
```

For a real envelope, supply the trusted public key as exactly 64 lowercase
hex characters without a newline and obtain the expected `sha256:` revision
independently. Use regular, single-link files with no symlink or `..` path
components. The [inspector](../../tools/image-inspector/src/main.rs) prints
a JSON summary with `"verified":"template_metadata"` after verification.
It cannot check artifact availability, active publication, live pins or
hardware execution. Use `just test-postgres` for the private database
contracts. The isolated Linux build and KVM steps require the disposable
host in the [qualification workflow](../../.github/workflows/orion-isolation.yml).
