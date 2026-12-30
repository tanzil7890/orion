# Snapshot manifest v1

Work package 22 authenticates checkpoint metadata and verifies stored bytes.
A successful cache load returns pinned, opaque chunks. Only the existing
[Linux Flash v2 path](../security/capability-model.md) can perform same-host
service recovery. No snapshot in this format can be resumed by the service yet.

## Reproduce the contract

From the repository root with the [workspace tools](../development/local-development.md)
installed, run

```bash
just test-snapshot
cargo run --locked -q -p snapshot-inspector -- \
  tools/snapshot-inspector/tests/expectation.json \
  tests/contract/snapshot-format/v1.json
```

The [fixture](../../tests/contract/snapshot-format/v1.json) has one memory
chunk and one filesystem chunk declaring 120 stored bytes in total. Its
synthetic data and deterministic test signer are public. They cannot
recover a VM. The inspector reads two regular files of at most 64 KiB
each. Use paths without symlink components. Supply the expectation from
a trusted source independent of the envelope. It contains a lowercase
hex Ed25519 public key, the trusted manifest descriptor and the expected
capture. Never accept these from the party submitting the snapshot.

The inspector checks the envelope and prints a JSON summary of its version,
backend, counts, declared size and digest. It neither opens referenced
chunks nor discloses identifiers, nonces or wrapped keys. Exit 2 means
incorrect arguments. Exit 1 means a read, validation or output failure.

## Encoding and authentication

[Snapshot](../../api/proto/orion/v1/snapshot.proto) is an internal reference.
`SignedSnapshotManifest` carries exact envelope bytes. Protobuf serialization
has no role in signature calculation.

1. Encode the [typed manifest](../../crates/orion-snapshot/src/manifest.rs)
   as compact UTF-8 JSON in Rust declaration order. Use decimal unsigned
   integers, canonical prefixed UUIDv7 identities and lowercase hexadecimal.
   All fields are required. No extensions, duplicate fields, alternative
   escaping, whitespace or trailing newline are accepted.
2. Sign the ASCII bytes `orion.checkpoint.manifest.v1`, one zero byte and
   the encoded manifest, in that order, with Ed25519. The outer JSON object
   contains `manifest` followed by `signature`, a 128-character hex string.
   The receiver requires byte-for-byte canonical re-encoding.
3. Hash the complete signed envelope with SHA-256. Its descriptor uses
   `manifest`, encryption `none` and compression `none`. The external
   reference pins the digest and exact byte length. A digest never
   grants permission to load or restore content.

The fixed development profile names Linux x86-64 Flash 0.20.0, the brokered
module ABI 2, a sandbox checkpoint created by the broker, invalidation of
network state and unexposed secrets. Capture binds organization, project,
snapshot, sandbox, lineage, generation and fence, plus SHA-256 identities
for the template, policy, eligibility evidence and CPU compatibility domain.
A positive creation timestamp is in Unix milliseconds. Up to 16 distinct
volume barriers are ordered by typed volume ID, with positive positions.

## Chunk and cache contract

Memory precedes filesystem data. Preserve signed order within each list.
At least one memory chunk is required. V1 allows at most 128 chunks,
64 MiB total stored bytes and 48 MiB of serialized memory payload across
all chunks. The last bound matches the Linux image transport. Each
descriptor binds `sha256:` plus 64 lowercase hex digits, stored size,
media type, compression `none` and encryption `aes256_gcm`.

The declared framing is a 12-byte nonce, nonempty ciphertext and a 16-byte
tag. The signed nonce must match the stored prefix. Reject repeated nonces
or digests within the manifest. The key ID uses 1–64 ASCII letters, digits,
underscores or hyphens. The wrapped key field represents 60 bytes in hex
for a wrapping nonce, a 32-byte encrypted key and a tag. Authentication
of ciphertext and key release remain work package 23.

`orion_artifacts::Store` exposes scoped streaming `get` and `put`. A trusted
store adapter must verify size and digest before returning a pinned reader.
`Cas::open_store` selects origin storage. `Cas::open` selects a separate
evictable cache. Use [cache_verified](../../crates/orion-snapshot/src/cache.rs)
with a trusted capture, manifest descriptor and public key. Both stores must
match the scope. Only a cache miss permits a fetch. Authenticate the envelope
before fetching chunks. A cold fill publishes the manifest last. Partial
fills can leave verified chunks available for reuse. Every successful load
rechecks the complete set and holds all pins through the lifetime of
`PinnedSnapshot`, even after the last read.

See the [integration tests](../../tests/integration/snapshot-roundtrip/cache.rs)
and [corruption runbook](../operations/snapshot-corruption.md). This is a
local storage contract. A cached manifest alone never means `Ready`.
