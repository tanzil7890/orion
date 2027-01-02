# 0020. Resolve a staged OCI image without extracting it

Accept the [OCI Image Layout](https://github.com/opencontainers/image-spec/blob/v1.1.1/image-layout.md)
as an offline registry in a disposable development worker. An operator
stages regular files into a read-only mount. The worker cannot fetch blobs,
use registry credentials, invoke a hook or execute the supplied image.
Resolve a tag to exactly one manifest. A caller can retain that digest and
request it after the tag moves. Missing bytes fail closed.

Check the index, manifest, every descriptor, config platform and ordered
diff IDs against the bytes read. Support a restricted Linux subset with
amd64 or arm64 and raw or single-member gzip USTAR layers. Reject ambiguous
paths, links, devices, privilege bits, sparse files, unsupported extensions,
whiteouts, platform conflicts, over-budget expansion and extra data.
Never call archive extraction. Retain only normalized immutable metadata.
Inspection cannot turn a Linux root filesystem into a Flash guest.

The optional Rust dependencies are tar without filesystem extensions and
flate2 with its Rust backend. Use Cargo.lock, generated notices and the
workspace dependency policy for both. The worker and signer features
are forbidden in release builds. Roll back by disabling the disposable
worker and retaining any pinned source bytes required for inspection.
