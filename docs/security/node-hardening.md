# Linux development boundary

The supervisor authenticates a dedicated child process and sends only fixed
fixture requests. There is no command text or guest filesystem. The child
sets a parent-death signal, checks parent identity again, disables privilege
gain and core dumps, and reduces file and descriptor limits. The process
continues to share the host user, namespaces and filesystem. These measures
are insufficient for untrusted workloads.

Use `just runner-smoke` on Linux as an unprivileged user with permission to
create local Unix sockets. The command verifies two independent activations,
fenced commands, stateful fixture increments, and successful process exit.
Production admission is always denied. The diagnostic command
`cargo run --locked -p orion-node -- doctor` emits a JSON assessment and
exits unsuccessfully until real isolation is qualified.

The next host tests require a dedicated machine with delegated cgroup v2,
KVM, mount, network and PID namespaces, resource accounting, an enforced
syscall policy and a reviewed filesystem policy. Test leaks and orphan
recovery on a disposable test host. Never relax permissions for a test.

The node locks the private .orion directory for a single active slot. It
syncs a versioned record before activation. A restart refuses a live owner or
an ambiguous record. After proving the recorded process has gone, it removes
only the fixed journal slot. It never signals a PID from disk. A separate
watchdog enforces the runner lifetime. These checks cover the model only.
Run `just test-runner` to include fault cases and repeated teardown.
