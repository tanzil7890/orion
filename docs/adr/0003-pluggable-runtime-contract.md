# 0003 · Backend boundary

A development adapter implements bounded, synchronous operations for an
in-memory model. The context binds authority, deadline and cancellation.
One mutable borrow serializes calls. Replace the dispatch layer with bounded
IPC before adding real I/O. Keep concrete adapters out of domain and policy.
Removing the development feature leaves the version-only control binary.
