# Encrypted checkpoint measurements

## Apple M3 test environment

On December 30, 2026 UTC the development machine ran macOS 26.5.2
(25F84), native ARM64 on an eight-core Apple M3 with 24 GiB of memory.
Rust 1.93.1 built the locked, optimized test target. All times below
are milliseconds, measured with the monotonic clock. Each path ran
sequentially, with one request at a time. Percentiles use nearest rank.
Compilation and setup are outside the timed sections.

## Local cache and origin

Run `just benchmark-snapshot`. Each of 101 trials creates a new data key,
signed manifest, 1,572,864-byte synthetic memory image and 19-byte workspace.
Each trial performs these three verified loads.

1. Start with an empty application cache. Read the local origin and fill
   the cache, including integrity checks and sync.
2. Evict the replica and repeat over a preconnected loopback TCP stream
   serving the same three objects in digest order.
3. Disconnect the origin and use only the populated cache.

Each timing includes receipt, metadata and chunk verification, data key
release, decryption and workspace comparison. The test verifies the exact
recovered image after the timer stops. Origin creation, encryption, explicit
eviction and socket setup are excluded. Operating-system caches stay warm.
An initial handshake race on macOS returned `WouldBlock`. The fixture now
waits up to five seconds for acceptance before starting a sample.

The [implementation revision](https://github.com/tanzil7890/orion/commit/d2dbcc239c7d4f762f33b2f3c7e3986a9505c4bb)
completed all 303 loads.

| Path | n | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Cache hit | 101 | 7.553 | 8.094 | 7.917 | 9.084 | 10.257 | 16.772 |
| Local origin | 101 | 32.783 | 46.698 | 38.018 | 61.308 | 175.449 | 564.313 |
| Loopback TCP | 101 | 35.578 | 44.333 | 42.279 | 61.822 | 87.131 | 92.243 |

A repeat after extracting the shared reporting helper completed another
303 loads. The local miss maximum varied substantially. These short runs
do not establish a stable tail-latency budget.

| Path | n | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Cache hit | 101 | 8.144 | 9.184 | 8.831 | 11.408 | 13.987 | 21.019 |
| Local origin | 101 | 33.193 | 42.533 | 41.935 | 49.087 | 54.256 | 56.748 |
| Loopback TCP | 101 | 37.022 | 48.602 | 46.803 | 57.529 | 99.606 | 145.576 |

## Remote compatibility fixture

Run `just benchmark-snapshot-remote` with curl and outbound HTTPS. The
test downloads only the [fixed public Orion fixture](https://github.com/tanzil7890/orion/blob/d2dbcc239c7d4f762f33b2f3c7e3986a9505c4bb/tests/contract/snapshot-format/encrypted-v1.json).
It sends no credentials or local payloads and requires an exact match
against the checked-in 2,717-byte file before decoding it.

Each of 31 trials uses a fresh curl process with TLS verification and a
bounded response. The first timing ends at the byte comparison. The second
includes that fetch, private store creation, importing the frozen objects,
one-use authenticated recovery, checking the image and removing the test
directory. There were no failures. With 31 samples p99 is the maximum.

| Path | n | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| HTTPS fetch only | 31 | 35.591 | 40.067 | 39.682 | 44.050 | 51.789 | 51.789 |
| HTTPS through one-use recovery | 31 | 64.936 | 73.271 | 71.790 | 84.938 | 87.335 | 87.335 |

This fixture carries just 29 bytes of synthetic memory and 24 bytes of
workspace. Internet routing, DNS and upstream caching are uncontrolled.
Use this result only for the small compatibility fixture. It cannot predict
1.5 MiB WAN transfer time. The broker has no remote restore endpoint.
None of these artifact measurements starts a VM. See the separate
[Apple VM measurements](flash-apple.md) and
[Linux KVM qualification](flash-baseline.md).

## Development broker build

The first Linux qualification restored the real VM across process
replacement. A later hibernate in the corruption suite timed out while
creating the next checkpoint. The broker logged a channel timeout. The
initial run had no per-stage timing, so the exact cost on that host
cannot be reconstructed.

Run `just benchmark-snapshot-commit` to exercise the development build on
a private local filesystem. These M3 measurements use 31 fresh, synthetic
1.5 MiB images and 19-byte workspaces per build. Commit starts after
constructing the safe point. Consume starts after reopening the exclusive
lineage. It includes authentication, decryption and durable removal. The
fixture excludes broker IPC, guest capture and VM initialization. The only
profile change between builds was `opt-level = 3` for `sha2`. This preserves
every integrity check, sync operation, resource limit and deadline.

| Build and path | n | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Original, commit | 31 | 252.898 | 267.424 | 266.353 | 280.779 | 300.320 | 300.320 |
| Original, consume | 31 | 223.113 | 231.974 | 228.477 | 257.587 | 290.235 | 290.235 |
| Optimized hashing, commit | 31 | 55.171 | 62.592 | 61.182 | 73.435 | 96.168 | 96.168 |
| Optimized hashing, consume | 31 | 22.559 | 24.532 | 24.500 | 28.429 | 29.062 | 29.062 |

## Linux KVM broker

The [December 30 qualification at 9c883af](https://github.com/tanzil7890/orion/actions/runs/52710757756/job/163132113740)
ran on an Intel Xeon 6975P-C, Linux 7.0.0-1021-aws x86-64, hosted
Ubuntu image 20261214.36.1. The authenticated API used a development
broker and the pinned release guest. With both runners and the broker
stopped, the first sealed memory object measured 1,566,085 bytes.

All six hibernations in the conformance test completed successfully.
The following monotonic broker timings are in **microseconds**.
For these six observations the median averages the two middle values.

| Stage | n | Min | Median | Max |
| --- | ---: | ---: | ---: | ---: |
| Check context, sync workspace and acknowledge capture | 6 | 277 | 290.5 | 342 |
| Wait for the serialized image and receive it | 6 | 3,172 | 3,328.5 | 3,845 |
| Seal and durably publish | 6 | 6,493 | 6,655 | 7,342 |

The one successful resume took 6,968 µs from the start of broker handling
through delivery of the authenticated image to the worker. This includes
workspace checks and consuming the receipt. Worker initialization,
reseeding and the next guest call occur outside that timer. The API test
verified the recovered counter, both new identity values, a fresh Wasm
call, the original file and retained revocation. All four tamper cases
failed closed. These sample counts cannot establish tail latency.

A separate performance run passed all 21,000 create, execute, rewind,
reseed and terminate cycles and the existing latency limits. At each of
the three batch boundaries the process had five open descriptors and
13,016 KiB RSS. Those cycles exercise resident guest state. They do
not measure 21,000 durable restores.
