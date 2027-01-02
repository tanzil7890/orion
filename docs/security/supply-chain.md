# Flash image and template security

Milestone 8 targets private development on disposable Linux x86-64
KVM hosts. The only executable image is the pinned Orion Flash guest. Keep
public serving, arbitrary image activation, Light and Explore disabled.
The Mac runtime has a separate profile and cannot load these templates.

## Trust boundaries

Treat registry data, worker output, delivery paths and cache contents as
untrusted. A compromised worker might substitute an image, forge a test
result, exhaust a host or try to steal signing credentials. Run the
[qualification workflow](../../.github/workflows/orion-isolation.yml) only
on reviewed code in a disposable environment without customer data or
deployment credentials. Never give an untrusted checkout privileged jobs.

The supervisor trusts the checkout and reviewed pins, runner administrator,
kernel, systemd, compiler, linker, runtime, audit tools, catalog operator
and database administrator. The build, capture and publication steps share
this host. A compromised runner could change both evidence and verifier.
The one-run signing key and local logs provide no independent attestation.

## What may enter a revision

1. **OCI inspection** runs in a separate non-root worker with a read-only
   staged layout, private network, no KVM and bounded CPU, memory, tasks
   and time. The [worker harness](../../deploy/images/builder/qualify.sh)
   stages generated fixtures only. Resolve a tag once and retain its
   manifest digest. Verify descriptor sizes and SHA-256, Linux platform,
   media types and ordered uncompressed layer digests. Reject unsafe paths,
   links, devices, special modes, unsupported records and excess expansion.
   The worker reads at most 16 MiB per stored layer, expands at most 32 MiB
   per layer and 64 MiB total, and accepts at most 4,096 records. It never
   extracts layers, executes hooks or supplies a root filesystem to Flash.
   See [ADR 0020](../adr/0020-oci-ingestion-and-orion-manifest.md).
2. **Guest reproduction** starts from the reviewed upstream, source and
   [Linux checksums](../../third_party/checksums/flash.sha256). The
   [isolated rebuild](../../tests/integration/image-build/hermetic.sh)
   stages the guest project and checksum-verified registry archives.
   Rust 1.95.0 builds offline with frozen dependencies in a separate
   non-root service without the checkout, developer home or KVM. Require
   byte equality with the conventional release build and the guest pin.
   Only reviewed dependencies may run build scripts in the initial build.
3. **Warm capture** runs the embedded guest in a separate KVM service
   without tenant, broker or signing inputs. Check that unseeded reads and
   identity requests fail. Scan the ELF, shared memory, scratch and packed
   bytes for known secret markers. Scanning can miss secrets, so never
   capture a customer VM. Exercise independent counters and fresh identities
   in two guests. Keep a root-owned reference to reject any other bytes
   before the admitted snapshot reaches the loader.
4. **Evidence** comes from the [supervisor](../../tests/integration/image-build/reports.py).
   Require four reports, each at most 512 KiB. The CycloneDX 1.6 inventory
   covers both complete lockfiles, including potentially unused packages.
   Its canonical bytes must match the
   [reviewed SBOM digest](../../third_party/checksums/flash-sbom.sha256)
   during collection. The signed manifest must bind this same digest.
   The vulnerability report requires cargo-deny 0.22.3 to find zero policy
   errors and zero advisory warnings on both target graphs. Other warnings
   remain counted. This check cannot detect unknown vulnerabilities or
   qualify the host OS. Compatibility requires digest-matched rebuild and
   KVM logs. Provenance ties the outputs to the Git revision, toolchain,
   adapter, lockfiles, sources and host executable.
5. **Signing** happens outside the worker. The publisher reconstructs the
   expected manifest from supervisor inputs, checks report contents and
   requires byte equality with the candidate before creating an ephemeral
   Ed25519 key. The revision is the SHA-256 of the canonical unsigned
   manifest. The domain-separated signature covers scope, name, sequence,
   exact guest, warm state, reports and the fixed script-only Flash v2
   profile. Reject unknown fields and alternative encodings. See
   [ADR 0021](../adr/0021-immutable-template-revisions.md).

Stop on a digest mismatch. Compare source, compiler flags, both lockfiles,
archive hashes and the regenerated inventory. Independently reproduce and
review any intended change before updating a pin. Never regenerate pins
automatically in a failing run.

## Publication and admission

The authenticated PostgreSQL development API enables catalog routes only
with a configured public key (`ORION__CONTROL__CATALOG_KEY`). Provision
it independently of worker output. `images:build` imports an already signed
envelope. The template progresses through draft, testing and published
states. A higher published sequence deprecates the previous revision for
that project and name. Inspection alone grants no activation rights.

The [qualification controller](../../tests/integration/postgres/admission.rs)
commits a pin for the exact published revision under the current key and
holds it through activation. The [node](../../services/orion-node/src/template.rs)
relies on the controller for live approval. It checks scope, signature,
revision and all six supplied objects even on a cache hit. It holds both
artifact readers while handing off the verified snapshot. Neither the
node nor the offline inspector queries the catalog for revocation.

## Revocation, backup and rollback

- Stop new admissions and revoke a suspect revision. Treat in-flight
  work separately. A pin protects retention and cannot authorize another
  dispatch after revocation. Reconcile lost holders before release.
  Collection clears only unpinned revoked envelopes. It preserves metadata,
  publication history, retry receipts and released holder records. Plan
  for the development limits of 64 revisions and 4,096 lifetime pin
  holders per project. Collection cannot reset these limits.
- If retaining evidence, protect the signed envelope, six exact objects,
  source revision and catalog history together. Record the trusted public
  key independently. Keep unencrypted tenant-empty memory private. Never
  log it or substitute it for an [encrypted tenant checkpoint](../adr/0016-one-use-encrypted-checkpoints.md).
  No cross-host backup restore is qualified. A stale database backup can
  lose revocations and pins. Block activation until both are reconciled.
- For rollback, disable the development paths and preserve the additive
  schema. To return to known-good inputs, requalify and publish a fresh
  higher sequence under a trusted key. Never lower the sequence or reuse
  an old approval.

Run `just test-image`, `just test-postgres`, `just test-snapshot` and
`just production-check` for the local guards. Require the isolated Linux
workflow for actual KVM admission and revocation. Public deployment still
requires independent security review, production key custody and rotation,
multi-machine recovery tests, load qualification and operational signoff.
