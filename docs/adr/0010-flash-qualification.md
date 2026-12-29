# 0010 · Run one fixed Flash component per isolated service

This historical decision covers `flash.v1`. [0011](0011-host-capability-brokers.md)
extends it with a separate brokered profile and a locked guest interpreter.

This decision extends [0009](0009-flash-version-pinning.md) for development.
The control API and node supervisor share a process and a single project.
An operator must choose the debug feature and runtime explicitly. The
ordinary server keeps its model. Release builds reject the feature.
No public traffic or user-supplied guest image is admitted.

## Admission and scope

The pinned SDK owns guest execution, vCPU interruption, in-memory snapshots,
clone and restore. Orion owns authorization, lease validation, codecs, limits,
health, retirement, the SDK adapter and conformance. The build uses Cargo
aliases and preserves upstream archives and metadata. The checked-in host
lock template substitutes the verified registry prefix before checking the
full SHA-256. The guest still starts from the verified archive lock.
The native graph pins the same patched system interface and C bindings as
the workspace. A changed graph or guest requires intentional review.

The two service accounts can connect to a protected Unix socket. The node
checks kernel credentials, exact service cgroup, effective limits, namespace,
capabilities and seccomp, then verifies the hello version and build digests.
The profile uses a minimal read-only root, private namespaces, no IP sockets,
AppArmor and an explicit device grant. The control process has no KVM access.
It never sends the bearer token to a runner. A slot publishes readiness only
after a clone, seed, real guest call and teardown. A missing or mismatched
slot supplies no capacity. A failed create never switches profiles.

The reconciler owns lifecycle changes. Calls use the scoped in-memory lease
directory directly. The runner accepts a single immutable lease for at most
30 seconds and one in-flight operation. It checks the monotonic deadline,
sequence, scope, sandbox, generation, fence and expiration. The node checks
reply correlation and data limits. A unique request ID prevents accidental
second execution. A duplicate is a conflict, with no replay of secret data.
The 4,096-call limit bounds the deduplication set.

On cancellation the node closes the write half of that runner connection.
The SDK interrupt watcher observes this during the call. A second watchdog
ends the process after the absolute deadline plus 100 ms. The node allows
another 100 ms for the terminal reply. An uncertain response retires the
slot and cannot be automatically replayed. On runner loss the next read
marks the sandbox failed. DELETE releases the record. No live guest or
authority transfers to a replacement. Process shutdown closes all channels
and the service manager stops bound units. There is no automatic restart of
the API and no durable state recovery for Flash. The fixture recovery journal
continues to cover the separate Milestone 2 smoke harness.

## Benchmark decision

This is the fixed-component CI matrix for handbook section 37. Full service
release testing will require the later workload, region and soak matrices.
Run 101 uncached template builds from the embedded bytes, time a separate
local staged read and comparison, then run 64 warm-ups and three batches
of 7,000 real KVM cycles. Collect all timings with a monotonic clock.
Include seeding in activation and rewind, vCPU interruption setup in exec,
and synchronous resource destruction in teardown. Count every failure.
A single error, stale state, collision, open descriptor change or excess
RSS growth fails the run. The 16 MiB RSS allowance includes the growing
uniqueness sets. No score can override these checks.

[Initial calibration](https://github.com/tanzil7890/orion/actions/runs/52272612565/job/161653061334)
completed 21,000 cycles. The initial 2 ms p95 and 6 ms p99 teardown estimates
failed. Measured p95 was 9.39–9.43 ms and p99 was 10.73–10.99 ms. The test
now records process CPU time separately to distinguish CPU use from elapsed
time in synchronous destruction. Never acknowledge a teardown early to
improve this metric.

The following per-stage CI ceilings include scheduling variation on shared
hosts. Apply both limits to the median of three batch percentiles. These
are development regression limits, subject to review on a new host class.

| Stage | p95 | p99 |
| --- | ---: | ---: |
| Clone and seed | 4 ms | 7 ms |
| First increment | 1 ms | 2 ms |
| Explicit rewind and seed | 1.5 ms | 3 ms |
| Synchronous termination | 13 ms | 18 ms |

Keep the original evidence when recalibrating. Report acquisition separately
using live single-use services. Use median and range for the smaller HTTP
sample. Remote downloads, arbitrary image execution, WAN latency, interpreters,
durable snapshots and multi-tenant saturation are outside this component test.

## Rollback

Stop the Flash control and runner units. Discard the disposable VM. Rebuild
with the original development feature and remove the runtime selector.
No data migration, host-wide permission change or snapshot conversion is needed.

## Host calibration amendment · December 28, 2026

The [AWS hardware run](https://github.com/tanzil7890/orion/actions/runs/52276389711/job/161665594565)
used the same image revision, guest and host binary as the reference run.
All 21,000 lifecycle checks passed. The cross-host gate correctly reported
a failure against the original Azure p95 teardown limit. Synchronous
destruction took 14.187–14.656 ms p95 on the AWS host while process CPU
was 0.496–0.504 ms p95. Retain that [failed calibration](../benchmarks/flash-aws-calibration.json).

Keep the original limits for Azure and unrecognized environments. Only when
both the guest kernel suffix is `-aws` and the virtualization detector
returns `amazon`, use 18 ms p95 and 21 ms p99 for elapsed teardown.
These provisional ceilings allow roughly 20% above the observed high batch
percentiles. The CPU gate is 1 ms p95 and 2 ms p99 on every host. Every
other stage and all correctness checks are unchanged. Regression tests
replay both reference distributions, require the original threshold to reject
the AWS data and inject CPU and elapsed regressions. A second host class
does not establish a production latency guarantee.
