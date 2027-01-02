# Orion Flash on a physical Apple M3

On December 30, 2026 UTC, [revision 31c71b7](https://github.com/tanzil7890/orion/commit/31c71b79ff211928afaf778dea283cefcf902ad3)
completed 1,000 sequential hardware VM lifetimes and 100,000 measured warm
Wasm calls with zero failures. Median warm latency was **12.916 µs**.
These are local developer measurements. The [Linux KVM regression budgets](flash-baseline.md)
apply to a different execution path.

## Physical verification

The Mac reported an Apple M3 with four performance and four efficiency
cores, 24 GiB of RAM, macOS 26.5.2 (25F84), native arm64, no translation
and `kern.hv_support=1`. The build used Xcode 26.6, SDK 26.5, Apple Clang
21.0.0, Python 3.12.8 and Rust 1.95.0. Rust 1.93.1 built the workspace.
The separate release host used only the Apple hardware backend of the pinned
SDK 0.20.0. The guest used `aarch64-unknown-none`, size optimization, one
code generation unit, stripped symbols, position-independent code and remapped
paths. Both clean checkout paths reproduced the same 1,356,480-byte ARM64 ELF.

```text
SHA-256 642a38fd50cbf7ce31d018b3db9732f93a867d41f5b7ed1f9df6d2fc1b537d57
```

The original clean PR tip `7027024` passed both hardware commands once Python
could find a trusted certificate bundle. The cold download initially failed
because neither OpenSSL trust path existed. The launcher now selects the
system CA file for unconfigured Mac Python. Both original archives were
downloaded again with TLS verification and checked against the existing pins.
No image or dependency digest changed.

From a clean tree at the linked revision, `just flash-mac-build` verified
archives, source revision, license, 58 guest and 173 host lock entries,
ELF layout, relocations and image digest. All three host tests passed.
The native executable passed strict ad hoc signature verification. Its only
entitlement was `com.apple.security.hypervisor`. Both `just flash-mac`
and `python3 -u tests/conformance/runtime/flash/apple.py verify` passed.
The former printed

```text
PASS Flash boot, counter rewind, identity refresh, module rejection, fuel and Wasm=42
boot_seed_us=5059 snapshot_us=106 restore_refresh_us=134 wasm_n=100 wasm_p50_ns=13000 wasm_p95_ns=15625
PASS fresh VM over stdin, Wasm=-41
PASS native Apple Silicon Flash VM 31c71b79ff211928afaf778dea283cefcf902ad3
```

The [shared verifier](../../crates/orion-runtime-flash/qualification/local.rs)
checked a seeded guest counter at 0, saved it at 1, incremented to 2,
restored 1 and required both identity halves to change. After rejecting a
malformed module and an unconditional loop, a single conditional loop binary
returned 42 with zero and was rejected with one. The [guest](../../guests/flash-component/main.rs)
sets 50,000 fuel units and returns a common rejection frame for interpreter
errors. The finite control and continued successful calls distinguish the
loop test from invalid bytecode or a host timeout. The ABI exposes no trap
subtype. The second signed process added a fresh counter of zero to −41.

The [public launcher cases](../../tests/conformance/runtime/flash/test_apple_vm.py)
included the documented doubling module (21 → 42 twice, −7 → −14, 0 → 0),
both signed 32-bit endpoints, unsupported imports, malformed data,
a 2,049-byte file, invalid arguments and the paired loop. The host passes
bytes to the embedded guest. Only the guest instantiates and runs Wasm.

## Timing distribution

Run `just benchmark-mac 1000` after the [Mac setup](../compatibility/flash-apple.md).
The batch uses a warm build cache and launches a fresh signed process for
each VM. It keeps every observation, including the first, with no outlier
filter or retry. The mean is arithmetic, median averages the middle pair
and p95 and p99 use nearest rank. Times below are **microseconds** except
for the two labeled resource rows.

| Stage | Count | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Create VM and load guest | 1,000 | 799.834 | 961.685 | 932.521 | 1,159.833 | 1,451.875 | 3,974.917 |
| Seed guest | 1,000 | 39.417 | 54.547 | 49.938 | 82.459 | 113.834 | 251.250 |
| First counter read | 1,000 | 10.791 | 13.383 | 12.875 | 16.125 | 20.375 | 81.542 |
| Snapshot | 1,000 | 62.709 | 73.163 | 70.667 | 84.875 | 113.875 | 283.083 |
| Restore | 1,000 | 15.166 | 19.656 | 18.666 | 27.250 | 35.667 | 73.291 |
| Refresh identity | 1,000 | 54.750 | 70.264 | 65.500 | 92.417 | 154.708 | 641.000 |
| First Wasm | 1,000 | 55.416 | 72.387 | 69.708 | 89.458 | 134.166 | 251.084 |
| Warm Wasm | 100,000 | 11.416 | 13.499 | 12.916 | 15.500 | 20.541 | 178.292 |
| Release through exit | 1,000 | 355.292 | 485.067 | 467.396 | 636.833 | 846.000 | 1,574.917 |
| Complete worker | 1,000 | 7,068.500 | 8,724.438 | 8,445.208 | 9,758.583 | 10,978.708 | 218,388.500 |
| Worker CPU time | 1,000 | 5,362.000 | 6,412.929 | 6,369.000 | 7,338.000 | 8,101.000 | 14,773.000 |
| CPU (% of one core) | 1,000 | 6.760 | 75.210 | 75.380 | 77.790 | 79.690 | 81.140 |
| Peak worker RSS (MiB) | 1,000 | 14.094 | 14.159 | 14.156 | 14.203 | 14.203 | 14.359 |

Creation includes the embedded image copy, layout checks, SDK boot and VM
creation before Orion seeding. The first read follows the seed call.
Restore and fresh entropy are timed separately. First Wasm is the first
module invocation after rewind. Each of the next 100 timed warm additions
per worker includes the guest transition, validation and interpretation in
a fresh store. Packet assembly and host result checks are outside that timer.

The [parent](../../tests/conformance/runtime/flash/apple_benchmark.py)
starts the termination timer when it releases the worker just before dropping
the VM. This includes the pipe signal, sandbox drop, summary output, process
exit and reaping. The process owns the Apple hypervisor context. Each worker
had a 30-second deadline, a private temporary directory and disabled core
dumps. The parent checked the exit status and removed the directory before
continuing. No Flash worker remained after the batch.

The full worker interval includes spawning, all verification calls, the
release handshake and exit. One worker took 218.389 ms. The data do not
isolate a cause for that outlier. Darwin `wait4` supplied per-worker peak
RSS in bytes and user plus system CPU time. CPU percent divides that time by
worker wall time. RSS excludes the parent, build tools and other processes.
It is not a measurement of all kernel or physical guest memory.

## Setup and build costs

Rustup installation took 10.42 s for the workspace and 11.81 s for Flash.
A separate first install of the four pinned Mac utilities took 6.47 s with
the toolchains present. These are single observations with network access.
The clean build used another checkout with an empty target directory and
populated Cargo registry. The cached column comes from the measured batch.

| Once per command | Clean build (ms) | Cached batch (ms) |
| --- | ---: | ---: |
| Stage and check dependencies | 793.2 | 161.2 |
| Build and validate guest | 21,092.3 | 100.7 |
| Test and build host | 24,272.1 | 204.7 |
| Sign, verify and read entitlement | 55.2 | 53.3 |

The clean build command took 46.33 s. The entire cached benchmark command
took 9.76 s. Repeating Cargo checks and signing for each sample would
dominate this workload. The benchmark verifies the inputs and signs once
under the checkout lock, then keeps each VM in a separate process. No
service, HTTP transport, durable storage, broker, multi-tenant traffic or
production latency guarantee is part of this measurement.

## Milestone 6 regression on the M3

On December 31, 2026 UTC, [8e4cea0](https://github.com/tanzil7890/orion/commit/8e4cea0f6c0303dbf2ad051d75ed5f21bf21125b)
passed native verification and returned 42 for the documented double
module. The same machine, image digest, release configuration and sampling
method above completed `just benchmark-mac 1000` with zero failures.
This measures the direct signed host path. It excludes the PostgreSQL
model and the Linux service. Times are in microseconds except for the
two resource rows. The worker maximum includes an outlier retained as
observed. This run does not establish its cause.

| Stage | Count | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Create VM and load guest | 1,000 | 772.292 | 842.377 | 821.876 | 942.583 | 1,175.084 | 2,553.833 |
| Seed guest | 1,000 | 36.333 | 43.077 | 41.270 | 52.000 | 66.875 | 115.625 |
| First counter read | 1,000 | 10.667 | 11.925 | 11.625 | 13.958 | 15.458 | 18.125 |
| Snapshot | 1,000 | 61.709 | 66.755 | 65.542 | 74.458 | 80.917 | 130.959 |
| Restore | 1,000 | 15.417 | 19.068 | 18.292 | 26.000 | 29.333 | 42.167 |
| Refresh identity | 1,000 | 52.500 | 61.186 | 58.270 | 69.125 | 86.333 | 423.500 |
| First Wasm | 1,000 | 54.250 | 62.398 | 60.792 | 75.667 | 86.792 | 100.667 |
| Warm Wasm | 100,000 | 12.083 | 12.939 | 12.625 | 14.667 | 16.708 | 77.625 |
| Release through exit | 1,000 | 339.333 | 398.527 | 385.000 | 481.125 | 634.292 | 953.084 |
| Complete worker | 1,000 | 6,593.750 | 7,458.613 | 7,159.625 | 8,124.000 | 9,020.750 | 186,566.625 |
| Worker CPU time | 1,000 | 5,205.000 | 5,604.199 | 5,499.000 | 6,244.000 | 6,964.000 | 10,676.000 |
| CPU (% of one core) | 1,000 | 5.720 | 76.870 | 76.980 | 78.440 | 80.140 | 82.050 |
| Peak worker RSS (MiB) | 1,000 | 14.078 | 14.157 | 14.156 | 14.188 | 14.203 | 14.375 |

With cached inputs, dependency preparation took 134.7 ms, guest build
and validation 100.5 ms, host tests and build 208.1 ms and signing and
verification 57.1 ms. These stages ran once outside the timing samples.

## Managed recovery revision

On December 31, 2026 UTC, the physical M3 above ran `just benchmark-mac 1000`
at [d48f76d](https://github.com/tanzil7890/orion/commit/d48f76d636d8ae1f73d6b9e66180bc6f601369db)
with zero failures. This measures the signed local VM using the same
methodology. The PostgreSQL controller and Linux storage broker are
outside these timings. Times are in microseconds except where indicated.

| Stage | Count | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Create VM and load guest | 1,000 | 794.125 | 934.008 | 870.042 | 1,070.875 | 2,188.500 | 20,264.625 |
| Seed guest | 1,000 | 39.375 | 49.144 | 45.333 | 73.125 | 115.375 | 533.708 |
| First counter read | 1,000 | 10.792 | 12.444 | 12.041 | 14.916 | 17.166 | 34.791 |
| Snapshot | 1,000 | 62.000 | 69.933 | 67.959 | 80.625 | 99.375 | 137.875 |
| Restore | 1,000 | 15.584 | 20.216 | 19.000 | 25.791 | 30.875 | 541.959 |
| Refresh identity | 1,000 | 54.167 | 65.189 | 61.000 | 82.875 | 139.875 | 274.208 |
| First Wasm | 1,000 | 55.250 | 66.462 | 64.062 | 82.917 | 117.167 | 172.292 |
| Release through exit | 1,000 | 342.208 | 476.008 | 418.854 | 648.000 | 1,590.708 | 3,949.916 |
| Complete worker | 1,000 | 7,140.083 | 8,375.821 | 7,849.145 | 9,748.167 | 12,460.625 | 235,527.417 |
| Worker CPU time | 1,000 | 5,392.000 | 6,029.690 | 5,942.000 | 6,743.000 | 7,247.000 | 10,432.000 |
| CPU (% of one core) | 1,000 | 4.430 | 74.410 | 75.700 | 77.370 | 79.630 | 80.890 |
| Peak worker RSS (MiB) | 1,000 | 14.078 | 14.159 | 14.156 | 14.203 | 14.203 | 14.375 |
| Warm Wasm | 100,000 | 11.542 | 13.475 | 12.708 | 15.083 | 18.666 | 2,189.625 |

Cached dependency preparation took 342.8 ms, guest build and validation
321.3 ms, host tests and build 311.5 ms and signing and verification
56.4 ms, each measured once outside the VM samples. The maximum worker
duration includes an observed 235.5 ms outlier. Its cause is unknown.

## Native HTTP follow-up

On January 2, 2027 UTC, the same M3 and OS ran the code at
[`703225c`](https://github.com/tanzil7890/orion/commit/703225c0e88a36c5e431963fd94f66ab38a97afa)
with local documentation changes only. Python 3.12.8 used
`http.client.HTTPConnection` to send the [41-byte doubling module](../compatibility/flash-apple.md#4-run-the-native-loopback-http-api)
to the authenticated listener. After the required guest self-test,
300 sequential POSTs each opened a TCP connection and ran a fresh
hardware VM. Each returned HTTP 200 and 42 for 21. No retries or discarded
samples. A monotonic clock measured each call from before creating the
connection through reading the complete response body. There was no
parallel load generator.

| End-to-end time | n | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Loopback POST (ms) | 300 | 5.686 | 7.034 | 6.834 | 8.300 | 13.061 | 24.398 |

Before the listener started, cached dependency preparation took 333.7 ms,
guest build and validation 297.2 ms, host tests and build 267.8 ms and
signing and verification 38.6 ms. The HTTP path reuses a private signed
executable and retains no VM between requests.

A separate `just benchmark-mac 300` run completed 300 signed VM lifetimes
and 30,000 warm Wasm calls without failures. It includes the full
verification sequence in each worker. The following timings use the
same definitions as above and exclude HTTP. Times are in microseconds
unless labeled. Warm call percentiles do not describe fresh HTTP requests.

| Stage | n | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Create | 300 | 776.500 | 1,070.982 | 846.083 | 1,595.375 | 6,978.292 | 13,378.417 |
| Seed guest | 300 | 38.334 | 53.333 | 43.562 | 99.500 | 203.541 | 381.167 |
| First counter read | 300 | 11.000 | 13.208 | 12.000 | 17.083 | 31.541 | 85.000 |
| Snapshot | 300 | 62.333 | 76.357 | 67.125 | 112.667 | 175.583 | 889.334 |
| Restore | 300 | 15.333 | 21.395 | 17.834 | 28.042 | 82.500 | 335.417 |
| Refresh identity | 300 | 53.333 | 76.869 | 60.459 | 101.417 | 347.291 | 1,082.250 |
| First Wasm | 300 | 55.084 | 71.043 | 63.604 | 95.709 | 164.667 | 396.917 |
| Release through exit | 300 | 348.916 | 475.830 | 408.354 | 768.834 | 1,249.584 | 4,835.459 |
| Complete worker | 300 | 6,824.084 | 9,108.241 | 7,332.958 | 11,867.084 | 33,450.666 | 202,670.958 |
| Worker CPU time | 300 | 5,245.000 | 6,170.027 | 5,612.000 | 8,880.000 | 13,529.000 | 13,857.000 |
| CPU (% of one core) | 300 | 6.680 | 75.300 | 76.680 | 78.040 | 81.000 | 81.840 |
| Peak worker RSS (MiB) | 300 | 14.078 | 14.160 | 14.156 | 14.203 | 14.219 | 14.359 |
| Warm Wasm | 30,000 | 12.125 | 13.406 | 12.709 | 15.291 | 20.333 | 230.750 |

Cached preparation, guest build, host tests and build, and signing took
131.8, 104.0, 208.8 and 52.6 ms respectively. The full worker reached
202.7 ms once. The cause was not established. Keep the one-use worker
boundary when investigating startup and teardown costs. These local
measurements establish no public service or Linux latency guarantee.
