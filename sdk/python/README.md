# Orion Python edge preview

Use Python 3.11+ on the disposable Linux node with the authorized client
account. This internal preview uses only the standard library. The controller
supplies a short-lived exec token over a private channel. Keep it and all
saved cursors out of command lines, logs and public files.

```python
from orion_edge import Client

client = Client("/run/orion-edge/exec.sock", token)
assert client.execute("echo", data="hello")["stdout"] == "hello"
call = client.session()
first = call.start("identity", window=16)
# Consume the first 16-byte chunk before saving this sensitive cursor.
saved = call.cursor()
rest = client.session(saved).resume()
assert rest["frames"][-1]["event"]["code"] == 0
```

The approved components are `read`, `increment`, `identity`, `fail` and
`echo`. For split input, call `start("echo")`, then `stdin(data)` and
`stdin(more, end=True)` with 1–128 UTF-8 bytes in total. One call allows
10–3,000 ms and up to 256 output bytes. Each subsequent request acknowledges
the previous batch. Use one sequential producer per session. A zero
window pauses output. Use `window_update(256)` to grant more credit,
`heartbeat()` to poll, or `cancel()` or `close()` to end the session.
A guest failure has an exit code and stderr. A terminal failure without a
guest exit has a null code and a reason in `result["exit"]`.

For a call with side effects, retain the session across connection failures.
If a reply is lost, call `resume()` on the same session. To reconnect on
another edge, restore the last consumed cursor on a client with the same
principal and assignment. A new start can repeat the effect. Clients never
retry automatically. On `EdgeError`, inspect `code` and `retry_after_ms`.
A missing or expired session or lost replay history requires reconciliation.
Cancellation cannot undo an effect.

The client pins the socket owner (UID 60976 by default), checks private path
permissions, and verifies the Linux peer credentials. For framing tests
run `python3 tests/integration/edge-node/preview_test.py` from the checkout
with Node 22.17+ installed. The [live exercise](../../tests/integration/edge-node/preview_live.py)
requires the isolated Linux workflow.
