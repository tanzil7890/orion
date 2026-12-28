# Orion Flash baseline · December 28, 2026

[Hardware run](https://github.com/tanzil7890/orion/actions/runs/52275386832/job/161662237005) · [Host and digests](reference-host.md) · [Machine-readable observations](flash-results.json)

The fixed component completed 21,000 create, invoke, rewind, verify and
terminate cycles on a hosted KVM VM. These timings describe one local guest
on this host class. Public network, placement and durable storage are absent.

## Component timings in milliseconds

Each cell is the median of three independent batch percentiles. The last
column shows run-to-run p95 variation. Each batch retained all 7,000 samples.
The per-batch p99 rank is 6,930. Samples use a monotonic clock and include
seeding and call interruption setup at their respective stages.

| Stage | p50 | p95 | p99 | p95 range |
| --- | ---: | ---: | ---: | ---: |
| Clone clean template and seed | 1.477 | 1.941 | 2.188 | 1.689–2.172 |
| First guest increment | 0.161 | 0.223 | 0.246 | 0.169–0.243 |
| Explicit rewind and reseed | 0.346 | 0.462 | 0.565 | 0.357–0.597 |
| Synchronous teardown | 5.770 | 9.508 | 10.719 | 9.086–9.569 |
| CPU consumed during teardown | 0.516 | 0.555 | 0.574 | 0.555–0.557 |

A clone creates an independent running guest. A rewind restores a live
instance to its original state. The first increment must return 1. After
rewind the counter must return 0. Two separate 64-bit values were checked
for uniqueness over all 42,000 seed events. There were zero unexpected
failures, rejections or duplicate observations in the timed batches.
This test detects repeated samples and state leakage. It cannot certify
the statistical properties of an entropy source.

The test checks descriptor count and resident memory after 64 warm-ups
and at every batch boundary. Descriptor count stayed at 5. RSS went
from 4,952 KiB to 7,144 KiB and includes the growing duplicate
detection tables. The 16 MiB allowance covers those tables. Measurements
are per process and exclude other host services.

## Loopback observations in milliseconds

The integration run measured real single-use services. The smaller samples
support a median and range. Each HTTP create observation includes a repeated
idempotent create, operation polling and a GET that confirms readiness.
Delete includes reading the ETag and confirming the tombstone. Replenishment
includes systemd restart delay and health polling. No WAN is involved.

| Stage | Count | Median | Range |
| --- | ---: | ---: | ---: |
| Acquire and verify a warm slot | 17 | 0.160 | 0.140–0.188 |
| HTTP create to observed Ready | 12 | 3.838 | 3.528–4.006 |
| HTTP create through first echo | 12 | 4.836 | 4.490–5.190 |
| HTTP delete to observed Deleted | 12 | 8.362 | 7.050–11.462 |
| Wait for two spares again | 12 | 231.874 | 231.473–257.711 |

Starting the first service with a staged binary and waiting for the ready
probe took 69.024 ms in a single observation. It includes
service startup, boot, self-test, admission and polling. The measured 231.874 ms median replenishment includes the 150 ms restart
delay and the polling interval. With only two slots, a burst can exhaust
capacity even when warm calls are fast. The fault suite
separately required capability refusals, malformed-input errors, a bounded
flood, a trap, a deadline, cancellation and a killed runner with a surviving
sibling. No fault is counted as a successful timing sample.

## Artifact locality

The worker embeds its guest. Artifact I/O below is measured separately.
The disk test uses a private copy on the checkout filesystem, advises
eviction of that file only and reads it twice. The kernel can ignore the
hint. A staged read under /run includes comparison with the embedded bytes.
The first native template build took 8.428 ms.

| 101 observations per stage | p50 ms | p95 ms | p99 ms |
| --- | ---: | ---: | ---: |
| Disk read after eviction advice | 0.601 | 1.440 | 1.455 |
| Immediate cached reread | 0.015 | 0.017 | 0.030 |
| SHA-256 after advised read | 0.199 | 0.202 | 0.214 |
| Staged read and byte comparison | 0.047 | 0.059 | 0.175 |
| Embedded load and snapshot | 7.965 | 10.931 | 12.956 |

## Reproduction and limits

Follow the [Flash guide](../compatibility/flash-function.md). The workflow
publishes the measurement log and prints HTTP observations. The
[benchmark gate](../../tools/benchmark/flash.py) checks the median of three
p95 and p99 results against [ADR 0010](../adr/0010-flash-qualification.md).
The initial teardown estimate failed in calibration. The teardown median was 5.770 ms
elapsed and 0.516 ms of process CPU time. The gap is consistent with time
spent waiting or descheduled. These counters cannot identify which kernel
operation dominated. Keep
the measured release of resources in the critical path of this test.

The stress harness reuses one trusted benchmark process for a sequential,
single-component load. The HTTP path uses one runner per lease. Neither
test measures regional service availability, open-loop throughput,
multi-hour production soak, full Linux startup or durable checkpoint restore.

## Second host class

The [AWS rerun](https://github.com/tanzil7890/orion/actions/runs/52276389711/job/161665594565)
executed the same binaries on a hosted Xeon 6975P-C with Linux
7.0.0-1021-aws. The original Azure threshold failed on elapsed teardown.
Its batch-median p95 was 14.637 ms, with 0.498 ms of process CPU time.
Warm clone and rewind p95 were 2.655 ms and 0.515 ms. All 21,000 lifecycles
passed correctness checks. See the [three original batches](flash-aws-calibration.json)
and [host calibration amendment](../adr/0010-flash-qualification.md).
The workflow detects this combination from the kernel and virtualization
provider, keeps the original Azure budgets and separately enforces process
CPU limits. Compare future results within each host class.
