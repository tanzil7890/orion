# 0008 · One lifetime per runner

Use a single warm spare for Linux development. Assign exactly one sandbox
and retire the process, socket and ownership together. Drop all environment
variables and use a sibling executable. Check PID and UID on both ends before
negotiation. The kernel releases abstract socket names when descriptors close.
The supervisor journals a single activation in a private directory and recovers by boot ID, PID and start time. The runner receives no persistent state, credentials or real guest binary.
It does not isolate arbitrary code. Roll back by disabling the feature and
retaining the standalone HTTP model.
