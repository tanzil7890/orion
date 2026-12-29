# Local API

Run from the repository root with the [toolchain](local-development.md) installed.
Choose a throwaway terminal session. Keep the token private. The server prints
one JSON line with the bound address and never prints the token.

```bash
export ORION__ENVIRONMENT=development
export ORION__CONTROL__PROJECT_ID=prj_018f7465-04d4-7000-8000-000000000001
export ORION__CONTROL__TOKEN="$(python3 -c 'import secrets;print(secrets.token_hex(32))')"
export ORION__CONTROL__LISTEN_ADDR=127.0.0.1:8080
just dev-fake
```

For a full demo using an isolated server and random credentials, run
`just test-contract`. It creates a sandbox, polls the operation, hibernates,
resumes, lists and deletes it, verifies the tombstone and shuts the server down.

To make a request manually, use a client with access to the same environment.
This example starts a distinct test process and stops it when the client exits.
Run only after the four exports above, with the listener port free.

```bash
cargo build --locked -p orion-control --features dev-fake
(
  target/debug/orion-control serve &
  pid=$!
  trap 'kill "$pid" 2>/dev/null || true; wait "$pid"' EXIT
  python3 examples/lifecycle.py
)
```

The API accepts one development principal per process. Health probes are
unauthenticated. Every project route requires bearer authentication. Use a
new random idempotency key for each intent. Repeat the exact same request and
key after a lost response. A reused key with different input returns 409.
Read the current ETag before delete, hibernate or resume. A stale tag returns
412. Poll the Location returned with 202. GET includes deleted resources.
Pagination uses a stable insertion boundary and five-minute scoped cursors.
Reusing an expired token, changing page size or changing scope fails.

This default server admits `auto` and `dev.v1`. Fixture calls are internal tests only.
The model simulates hibernation entirely in memory. All state and retry
history disappear on exit. There is no shell, real guest, network broker,
persistent volume, durable checkpoint or production mode.

| Bound | Value |
| --- | --- |
| Simultaneous connections and connection lifetime | 64 and 5 seconds |
| Request body and read buffer | 16 KiB and 32 KiB |
| Pending operations | 128 |
| Sandboxes including tombstones | 1,024 |
| Operations including retained retry history | 4,096 with 1,024 reserved for deletion |
| Page size and active cursors | 100 and 1,024 |

Stop with Ctrl+C or SIGTERM. The listener stops accepting requests, waits for
bounded connections and drains pending work. Restart only when it is safe to
discard the in-memory model.


## Flash development API

The [Flash qualification guide](../compatibility/flash-function.md) covers
the original Linux profile and three additional authenticated POST routes.
The [Flash v2 guide](../security/capability-model.md) documents the opt-in
`/calls` route and same-host hibernate and resume. Both require a signed
policy. The development model has no broker access.
A request for `flash.v1` never falls back to the model. Keep the development
token local and discard all state after the test.
