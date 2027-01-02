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

## 4. Run the native loopback HTTP API

Run `just test-mac-http` for an end-to-end check with a temporary token,
an ephemeral loopback port and automatic shutdown. It verifies ten new VM
calls, including a malformed module, an unsupported import and an infinite
loop. It also checks denied requests and the checkout lock. The portable
command `python3 tests/conformance/runtime/flash/test_apple_http.py` runs
the refusal tests only.

For interactive use, create the `target/double.wasm` example above and
use a trusted, local terminal. Keep shell tracing off. Generate a fresh
credential in this shell and start the launcher in the background.

```bash
export ORION__ENVIRONMENT=development
export ORION__CONTROL__PROJECT_ID=prj_018f7465-04d4-7000-8000-000000000001
export ORION__CONTROL__TOKEN="$(python3 -c 'import secrets; print(secrets.token_hex(32))')"
export ORION__CONTROL__LISTEN_ADDR=127.0.0.1:8081
python3 -u tests/conformance/runtime/flash/apple.py serve &
server=$!
```

Wait for the startup line `{"mode": "flash-apple", "listen": "127.0.0.1:8081"}`.
If startup fails, do not send credentials. The server accepts only
`127.0.0.1`. Port 8081 is the default and port 0 selects an ephemeral port.
For a foreground server with the same settings use `just flash-mac-serve`.

In the same shell as the background example, run the following. The
authorization header arrives on curl's stdin so the secret stays out of
the command line. Avoid verbose HTTP logging.

```bash
printf 'header = "Authorization: Bearer %s"\n' "$ORION__CONTROL__TOKEN" |
  curl -q --noproxy '*' --http1.1 --config - --silent --show-error --fail \
    -H 'Content-Type: application/wasm' -H 'Orion-Argument: 21' \
    --data-binary @target/double.wasm \
    "http://$ORION__CONTROL__LISTEN_ADDR/dev/v1/projects/$ORION__CONTROL__PROJECT_ID/flash/run"
```

Expect `{"mode": "flash-apple", "result": 42}`. Stop the background
listener and clear the settings.

```bash
kill -TERM "$server"
wait "$server"
unset server ORION__CONTROL__TOKEN ORION__CONTROL__PROJECT_ID
unset ORION__CONTROL__LISTEN_ADDR ORION__ENVIRONMENT
```

The listener holds the checkout lock, signs and verifies a private worker
copy once, then verifies a real VM boot and guest behavior before it
listens. It accepts a single development principal with a 32–128 character
URL-safe token. Both `GET /health/ready` and the project-scoped POST require
that credential. Readiness reports the successful startup check. Each
accepted POST starts a fresh signed worker, passes raw Wasm on stdin and returns
the signed 32-bit integer from the guest. No host path is accepted. The
listener stores no request history, retry keys, guest files or snapshots
between calls. The service credential is removed before invoking build tools.
The worker receives only its minimal launcher environment.

Use HTTP/1.1 with the exact numeric Host and port, one request per
connection, a fixed Content-Length, `application/wasm` and a canonical
decimal i32 `Orion-Argument`. The 8–2,048 byte module and guest limits
above apply. The server handles one request at a time with a five-second
read budget, an 8 KiB header limit and the 30-second worker deadline.
Duplicate headers, browser origins, forwarding headers, arbitrary routes
and transfer encodings are rejected. SIGTERM and Ctrl+C stop the listener
after the active request drains. A lost response can hide a completed call.

| Response | Meaning |
| --- | --- |
| 400, 408, 413, 415 or 431 | Invalid request, read deadline, oversized input, wrong media type or oversized headers |
| 401 or 404 | Missing or invalid token, or unknown route or project |
| 422 | Guest refused the module, including fuel exhaustion |
| 503 or 504 | Worker failed or timed out |

This is a private developer transport for trusted fixtures. Keep it off
proxies, tunnels and public interfaces. It offers no lifecycle or broker
operations. `just dev-mac` continues to serve the separate lifecycle model.
Neither service falls back to the other.

## 5. Choose the right test target

| Task | Where to run it |
| --- | --- |
| API model, domain logic, state machine and HTTP contracts | Mac or Linux |
| Real native Flash guest, in-memory rewind, local module, loopback HTTP and warm timings | Physical Apple Silicon Mac with virtualization available |
| ARM64 cross-build, target dependency policy and image checks | Linux CI |
| Native compilation, signing, repeat build and hardware refusal | Hosted ARM Mac CI when virtualization is unavailable |
| KVM, cgroup v2, AppArmor, namespaces, protected sockets, authenticated API, brokers and persistent recovery | [Isolated Linux qualification](flash-function.md) |

The Mac launcher and its opt-in HTTP listener stay separate from the
authenticated Linux worker. Neither Mac path can exchange snapshots. No
shared worker, public listener, privileged daemon, persistent key or
release feature is installed.

Run `just test-mac` on a physical Mac. This includes `just check`,
`just production-check`, the two-lifetime verifier, the local module
tests and the physical HTTP check. Run `just security` with network access
and `just release-check` from a clean checkout. On a Mac without virtualization use the portable
checks and `just flash-mac-build`. For an HTTP model only, see
[`just dev-mac`](../development/local-development.md).

## 6. Measure repeat execution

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
