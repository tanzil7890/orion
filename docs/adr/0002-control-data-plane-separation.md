# 0002 · Control and execution

Scope reads and mutations to a project and authorize retries on entry. Commit
the desired state, operation, idempotency association and work together under
one local writer. Only an in-memory model can run under this lock. Use a
transactional repository and separate fenced workers before adding remote
or blocking adapters. Stop the development process to discard local state.
