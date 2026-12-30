# Run Orion Flash locally on Apple Silicon

Use a physical Mac, a native ARM64 terminal and your normal user account.
The developer command builds a freestanding guest, embeds it in a signed host
and requests a hardware VM through Apple's [Hypervisor framework](https://developer.apple.com/documentation/hypervisor).
You can develop Flash functions without installing Linux. Use trusted test
modules only. The [design decision](../adr/0013-native-apple-development.md)
defines the limits of this local mode.

## 1. Check the Mac

Use a native shell outside Docker or another VM. Install Xcode developer
tools with `xcode-select --install` if needed. With native Homebrew,
`/opt/homebrew/bin/brew install python` supplies Python 3.11 or newer.
Alternatively use the ARM64-capable [Python installer](https://www.python.org/downloads/macos/).
Install [rustup](https://rustup.rs/) if missing. Keep existing installations
when they meet the checks. From a trusted Orion checkout run

```bash
uname -m
/usr/sbin/sysctl -n kern.hv_support
xcrun --sdk macosx --show-sdk-path
python3 -c 'import platform, tomllib; print(platform.machine())'
python3 tools/mac.py setup
export PATH="$PWD/.orion/bin:$PATH"
just setup-mac
just doctor-mac
```

Expect `arm64`, `1`, a valid SDK path, `arm64` and compiler host
`aarch64-apple-darwin`. Repeat the PATH export in new shells if using
checkout-local tools. Setup checks versions first. It installs missing
ARM64 just 1.40.0, Buf 1.50.0, cargo-deny 0.22.3 and Gitleaks 8.24.3 from
their official releases under `.orion/bin`, checking each SHA-256 before
installation. It never replaces an existing binary there. Review any
conflicting path. No shell startup files or global Rust default change.
The equivalent pinned toolchain commands are

```bash
rustup toolchain install 1.93.1 --profile minimal --component rustfmt --component clippy
rustup toolchain install 1.95.0 --profile minimal --target aarch64-unknown-none
```

If the architecture is wrong, reopen a native Terminal and use ARM64 Python
and rustup. A missing virtualization flag blocks execution. Do not use sudo,
change system protections or grant another executable the entitlement.

## 2. Verify two real VM lifetimes

```bash
python3 -u tests/conformance/runtime/flash/apple.py verify
```

The equivalent shortcut is `just flash-mac`. The first run needs network access
for package metadata and pinned crates. Builds reuse the Cargo cache. To check
a fully populated cache offline, supply `--cache /path/to/registry/archive-directory`
before the subcommand. The directory must contain the original crate archives.
For a compile and signature check only, use `just flash-mac-build`.

The verifier checks the registry revision, license, archive checksums and locks.
It builds the same [guest source](../../guests/flash-component/main.rs) as Linux
for `aarch64-unknown-none`, validates its entry point, permissions and relative
relocations and checks the [digest for the native compiler](../../third_party/checksums/flash-apple.sha256).
It tests and builds the isolated ARM64 host, signs that executable ad hoc and
checks its sole entitlement, `com.apple.security.hypervisor`. The guest ELF
is data. Never execute it directly.

A successful hardware run must do all of the following.

1. Seed the guest with OS randomness. Read zero, increment to one and save
   a process-local snapshot. Increment again, restore one and replace both
   identity samples.
2. Reject malformed bytecode and exhaust the fuel of a valid infinite loop.
   Successfully invoke `run(41, 1)` a hundred times and obtain 42 each time.
3. Exit the host and start a fresh signed process using the stdin module path.
   The same addition module must return −41 from `run(-41, 0)`.
4. Print `PASS native Apple Silicon Flash VM` and the checked-out Git revision.
   Record the revision, macOS version, ARM64 digest, timing line and both results
   from a clean checkout. A compiler pass or a missing-hardware refusal
   cannot establish VM execution. See the [physical M3 run](../benchmarks/flash-apple.md).

Each worker has a 30-second wall limit and core files disabled. The timed
boot includes seeding. Snapshot and restore with refresh are single samples in
microseconds. The p50 and p95 cover 100 warm guest calls in nanoseconds, including
in-guest validation and interpretation. They exclude build, signing, process
startup and API transport. Keep these results separate from the
[Linux lifecycle measurements](../benchmarks/flash-baseline.md).

## 3. Run your own function

Use an import-free binary Wasm module of 8–2048 bytes exporting
`run(i32, i32) -> i32`. The first argument comes from the CLI and the second
is the current guest counter. The guest limits each call to 50,000 fuel units,
one 64 KiB memory, one table with at most 64 elements and a recursion depth
of 32. There is no WASI or direct filesystem or network access.

This example creates a module equivalent to `return arg * 2` and prints 42
on the final line. The input file is read by the launcher and sent over stdin.
The signed host receives no user path.

```bash
mkdir -p target
python3 - <<'PY'
from pathlib import Path
Path("target/double.wasm").write_bytes(bytes.fromhex(
    "0061736d0100000001070160027f7f017f030201000707010372756e0000"
    "0a09010700200041026c0b"))
PY
python3 -u tests/conformance/runtime/flash/apple.py run target/double.wasm 21
```

With just installed, use `just flash-mac-run target/double.wasm 21`. Each call
starts fresh. The launcher refuses symlinks, devices, pipes, out-of-range
arguments and concurrent sessions in the same checkout. It clears the worker
environment apart from the system search path and a temporary directory.

## 4. Choose the right test target

| Task | Where to run it |
| --- | --- |
| API model, domain logic, state machine and HTTP contracts | Mac or Linux |
| Real native Flash guest, in-memory rewind, local module and warm timings | Physical Apple Silicon Mac with virtualization available |
| ARM64 cross-build, target dependency policy and image checks | Linux CI |
| Native compilation, signing, repeat build and hardware refusal | Hosted ARM Mac CI when virtualization is unavailable |
| KVM, cgroup v2, AppArmor, namespaces, protected sockets, authenticated API, brokers and persistent recovery | [Isolated Linux qualification](flash-function.md) |

The Mac command stays separate from the HTTP service and its authenticated
Linux worker. It cannot import or export snapshots. No shared worker, public
listener, privileged daemon, persistent key or release feature is installed.

Run `just test-mac` on a physical Mac. This includes `just check`,
`just production-check`, the two-lifetime verifier and the public module
tests. Run `just security` with network access and `just release-check`
from a clean checkout. On a Mac without virtualization use the portable
checks and `just flash-mac-build`. For an HTTP model only, see
[`just dev-mac`](../development/local-development.md).

## 5. Measure repeat execution

Run `just benchmark-mac` for 300 sequential VM lifetimes or
`just benchmark-mac 1000` to reproduce the [M3 report](../benchmarks/flash-apple.md).
The allowed range is 1–1,000. The command verifies and signs once per
batch and retains a fresh process per VM. Every sample checks counter
rewind, identity refresh, fuel and 100 warm results. Failures stop the
batch. Build and signing times appear in milliseconds before the worker
statistics in nanoseconds, bytes and percent. Keep the full output,
including revision and image digest.

## Troubleshooting and cleanup

Compiler output lives under `target/flash-apple/{guest,host}` in the
corresponding `metadata.log`, `rustc.log`, `test.log` or `build.log`. For a
digest mismatch, compare the compiler host and version with the pinned inputs,
then reproduce in a fresh checkout. Keep the check enforced. If signing fails,
check the selected SDK and run the build from a writable local checkout.
A second session needs its own worktree. After exiting, the generated
`target/flash-apple` directory and example Wasm file can be discarded without
affecting Linux state. The default development server remains unchanged.

If Python has no configured TLS roots, the launcher uses the macOS
`/etc/ssl/cert.pem` bundle. Check `python3 -c 'import ssl; print(ssl.get_default_verify_paths())'`
and any explicit `SSL_CERT_FILE` or `SSL_CERT_DIR` settings on certificate
failure. Keep verification enabled. If the public GitHub API is rate limited,
run `gh api /repositories/883829350 > target/orion-source.json` after creating
`target/`, then `ORION_SOURCE_RECORD="$PWD/target/orion-source.json" just flash-mac`.
Only public repository metadata goes into this file.
