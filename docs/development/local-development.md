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

On Apple Silicon, follow the [native Flash instructions](../compatibility/flash-apple.md)
for the isolated Rust 1.95.0 toolchain and ARM64 VM command. The ordinary
workspace keeps its pinned version. Run `just test-contract` for the portable
API model and leave the complete Linux qualification to CI.
