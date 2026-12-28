# Development environment

Use Git, a native C linker, rustup with Rust 1.93.1, rustfmt and Clippy,
just 1.40.0, Python 3.11+ and Buf 1.50.0. From the repository root run `just bootstrap` and `just check`.
The doctor reports presence of prerequisites without modifying the host.
Run `cargo run --locked -p orion-control -- --version` for the version.
No database, cloud account, KVM or daemon is required.
