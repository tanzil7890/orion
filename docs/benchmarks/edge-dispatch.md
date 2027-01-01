# Regional routing measurements

Run `just benchmark-edge` with the locked workspace and Rust 1.93.1.
These are single-threaded release microbenchmarks using an elapsed timer
per successful operation, arithmetic mean and nearest-rank percentiles.
They measure separate paths. Do not add the rows together.

## Apple M3

[Revision cd71fc9](https://github.com/tanzil7890/orion/commit/cd71fc9e447965f9648780e61e1661c51de32920)
ran natively on an eight-core Apple M3 with 24 GiB memory and macOS
26.5.2 (25F84). The table uses microseconds.

| Operation | Samples | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Offline route verification | 10,000 | 33.042 | 35.466 | 34.708 | 38.667 | 47.083 | 155.041 |
| Cached edge dispatch | 5,000 | 33.750 | 35.715 | 34.959 | 39.417 | 42.000 | 98.083 |

[Verification](../../tests/performance/exec-dispatch/verify.rs) rotates
through 64 presigned credentials after 128 warmups. It excludes the clock
read and checks each decoded binding and subject.
[Dispatch](../../tests/performance/exec-dispatch/dispatch.rs) uses 100
independent gateway instances, each with a pushed record, one warmup and
50 distinct requests. It includes token verification, admission, cache
checks and dispatch to a no-op backend. Rate limits stay enabled. Any
lookup fails the test.

Both exclude compilation, signing, request construction, sockets, node
processing and guest execution. Neither measures Apple VM startup or
establishes a production or end-to-end latency guarantee. Keep
[Flash lifecycle thresholds](flash-baseline.md) separate.

## Linux repository job

The [Ubuntu 24.04 x86-64 job](https://github.com/tanzil7890/orion/actions/runs/53063597784/job/164314221728)
ran the same two release tests at the same revision. Values are
microseconds. Hosted runner placement and CPU contention can vary.

| Operation | Samples | Min | Mean | Median | p95 | p99 | Max |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Offline route verification | 10,000 | 42.954 | 45.318 | 44.798 | 50.879 | 54.005 | 83.104 |
| Cached edge dispatch | 5,000 | 42.292 | 44.335 | 43.788 | 49.761 | 54.007 | 78.576 |

## Linux KVM continuity check

The [separate Flash job](https://github.com/tanzil7890/orion/actions/runs/53063597764/job/164314221896)
ran the debug edge, node and preview client over protected sockets on
Ubuntu 26.04 x86-64, kernel 7.0.0-1024-azure, with PostgreSQL 18.7.
After issuance the controller exited and the supervisor stopped PostgreSQL.
The edge reported the following aggregate counters in `ORION_EDGE_METRICS`.

| Edge process | Forwarded frames | Node lookups | New node connections | Reuses |
| --- | ---: | ---: | ---: | ---: |
| Before drain, with pushed route | 7 | 0 | 1 | 6 |
| After replacement, initially empty | 3 | 1 | 1 | 3 |

The replacement reused its lookup connection for all three forwards.
The unchanged node recorded ten frames and six worker calls. Both
services recorded authentication, directory, dispatch and total time
as disjoint microsecond buckets. All ten edge totals fell within 5 ms.
Those totals include the node round trip and any guest call. They exclude
client socket I/O and the time stopped for replacement. This small
functional sample supports continuity checks only. It cannot establish
tail latency, regional network cost or fleet throughput.
