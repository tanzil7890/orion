# Orion TypeScript edge preview

This internal Unix client uses Node built-ins only. Use Node 22.17+ and
run a local `.mts` caller with `node --experimental-strip-types caller.mts`.
The controller supplies the exec token over a private channel to the
authorized account on the disposable Linux host. Keep tokens and cursors
out of logs, command lines and public files.

```typescript
import { Client } from "./orion_edge.mts";

const edge = new Client("/run/orion-edge/exec.sock", token);
const { stdout, stderr, exit_code } = await edge.execute("echo", "hello");
const session = edge.session();
const first = await session.start("identity", 500, 256, 16);
// Consume the first 16-byte chunk before saving the sensitive cursor.
const saved = session.cursor();
const rest = await edge.session(saved).resume();
```

The client requires trusted path ownership and pins the socket owner
(UID 60976 by default). The edge verifies client credentials. The
[Python preview](../python/README.md) documents the same permitted Flash
components and limits. Use one producer and await each call before the
next. Each request acknowledges the previous batch. For `echo`, send
one or more `stdin(data, end)` inputs, marking the final chunk with
`true`. Use `windowUpdate(bytes)`, `heartbeat()`, `cancel()` and `close()`
to manage credit and session state.

Retain the session for any command with side effects. After a lost reply,
use `resume()` with the same identity and assignment. A fresh start can
repeat the effect. Clients never retry automatically. An `EdgeError`
reports `code` and an optional `retry_after_ms` hint. Lost replay history
requires reconciliation. A terminal guest response includes `exit_code`
and `exit.reason`. The code is null when no guest exit was confirmed.

Run `python3 tests/integration/edge-node/preview_test.py` from the checkout
to exercise both clients against a private test socket.
