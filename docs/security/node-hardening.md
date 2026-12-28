# Linux isolation qualification

[Milestone 2 test evidence](https://github.com/tanzil7890/orion/actions/runs/52263606500/job/161623216266)
covers the shipped fixture on an ephemeral x86-64 Linux host. The job
observed kernel 7.0.0-1021-aws and KVM API 12. Check the run log for the
exact kernel and systemd build on each rerun. A passing job applies only to
the image, service files and fixed workload tested.

## Reproduce and review

1. Run `just check`, `just test-runner` and `just production-check` as a
   non-root Linux developer. The original abstract socket process harness
   shares the host account and namespaces. Use it only for built-in fixtures.
2. For system tests use the repository's isolated Linux workflow on the
   designated work branch. It runs on a fresh GitHub-hosted Ubuntu 26.04 VM.
   Only a trusted push to that branch can trigger this job. Review changes to
   the workflow, test installer, units and binaries before pushing. No PR
   code, repository secrets or persistent machines are required.
3. The job verifies KVM API 12 from a distinct, temporary unprivileged
   service. It then stages the node and fixture in separate roots, loads
   the enforced AppArmor policy and runs the fault harness. The installer
   creates disposable OS accounts and system units. Never run it on a
   workstation, shared server or production node. Discard the VM afterwards.
4. Check every PASS line, both slot confirmations, the forced failures and
   the final restart. An unexpected failure blocks this profile. Preserve
   ambiguous journal records for review. Stop all three units and discard
   the disposable host to roll back. No production setting is changed.

## Boundary

The node checks clock progress, available disk space (at least 1 GiB),
namespace handles, cgroup v2 controllers and exclusive, synced journal I/O.
It verifies peer UID, group, host PID, inner PID 1, service cgroup, effective
and bounding capabilities, syscall filtering, no privilege gain and the
actual controller files before dispatch. Each fixed service slot gets its
own UID with no capabilities, a read-only minimal root, four private
namespaces, a mandatory AppArmor label, a seccomp allowlist with further
denials and an empty network. The runner tests effective policy denial
against a readable canary. Node credentials, configuration, service sockets
and KVM are unavailable to the fixture. Only the node can bind its control
socket. Standard output is discarded. Diagnostic errors go to the journal.
Fixture values travel exclusively in correlated frames.

| Control | Per-slot limit including process overhead | Evidence |
| --- | --- | --- |
| CPU | 10 ms per 100 ms | Readback and throttling under load |
| RAM and swap | 64 MiB and zero swap | Readback and forced OOM of slot A |
| Threads and processes | 16 | Task creation refusal and controller events |
| I/O | 16,000,000 bytes/s per direction on the root device | Kernel readback of both caps, no throughput claim |
| Scratch | 4 MiB private noexec tmpfs | Full disk, cleanup and subsequent execution |
| Files | 32 descriptors, 8 MiB per file, zero core size | Hard limits and descriptor exhaustion |
| Lifetime | 2.5 s lease with 25 ms reserve, independent 20 s service ceiling | Stalled supervisor and exit code 124 |

A [second run](https://github.com/tanzil7890/orion/actions/runs/52266108869/job/161631422679)
confirmed the node refuses a changed CPU quota before writing ownership.

The node journals boot ID, PID, start time, slot and lease before activation.
Recovery reconciles the fixed record against the host and blocks ambiguous
ownership. Systemd binds both slots to the node and kills remaining tasks as
a group. The node waits for cgroup deletion before retiring each record.
The tests check invalid traffic, stale mutations, replay, resource failure,
node and runner death, a live descendant during shutdown, independent hard
stop and successful reactivation after each crash. They check process handles,
namespace IDs, host mount visibility, sockets and journal state.

## Scope

The ordinary doctor command reports hardware access and always rejects
production admission. The isolated command only accepts the fixed profile.
The clocks share one host. No distributed authority, storage, live tenant,
general guest upload, external network or host secrets are supported.
