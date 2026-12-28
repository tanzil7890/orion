# 0008 · One lifetime per runner

Use a single warm spare for Linux development. Assign exactly one sandbox
and retire the process, socket and ownership together. Drop all environment
variables and use a sibling executable. Check PID and UID on both ends before
negotiation. The kernel releases abstract socket names when descriptors close.
The supervisor journals a single activation in a private directory and recovers by boot ID, PID and start time. The runner receives no persistent state, credentials or real guest binary.
It does not isolate arbitrary code. Roll back by disabling the feature and
retaining the standalone HTTP model.

## Isolated Linux profile

Let the system service manager create the empty pool before any lease is
sent. Each service instance owns a distinct UID, private PID, network, IPC
and mount namespaces, a capped scratch mount and a named cgroup. This moves
privileged setup out of the node and bounds descendants even if it dies.
The fixture uses two preassigned slots and consumes them once in order.
No dynamic unit names come from a workload.

The node owns the only writable side of the socket directory. The runner
sees a read-only bind mount. It checks directory and socket ownership and
modes because parent-namespace PIDs are invisible from the private PID
namespace. The node verifies kernel peer credentials, the live process and
its service cgroup. Only then may it send the fixed profile, absolute
monotonic expiry and lease. The legacy activation is forbidden here.
A versioned journal also records the fixed slot. Recovery blocks until the
old identity and its cgroup are gone. Unknown state needs operator review.
Rollback stops these disposable units and retains the unprivileged harness.
