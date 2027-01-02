# Orion Python edge preview

Use Python 3.11+ and the standard library under the enrolled test account
on the disposable Linux host. The controller supplies a short-lived exec
token over a private channel. Keep tokens, saved cursors and private keys
out of command lines, logs and shared files. Production serving is disabled.

## Local Unix socket

`Client` checks private path permissions, pins the socket owner
(UID 60976 by default) and verifies Linux peer credentials.

```python
from orion_edge import Client

client = Client("/run/orion-edge/exec.sock", token)
assert client.execute("echo", data="hello")["stdout"] == "hello"
call = client.session()
first = call.start("identity", window=16)
# Consume the first 16-byte chunk before saving this sensitive cursor.
saved = call.cursor()
```

To finish on this edge, call `client.session(saved).resume()`. For a
handoff, pass the cursor privately to the next client before resuming.

## Private TLS listener

The [two-kernel fixture](../../tests/integration/edge-node/private_hosts.py)
provisions a separate client identity and an isolated network. Given a
cursor saved after consuming the first identity chunk, the same principal
can resume through the second edge while the assignment remains valid.

```python
from orion_edge import PrivateClient

remote = PrivateClient(
    "10.77.0.2", 9444, token, identity="/run/orion-flash-config/tls/client"
)
rest = remote.session(saved).resume()
assert [frame["sequence"] for frame in rest["frames"]] == [3, 4]
assert rest["frames"][-1]["event"]["code"] == 0
```

Use the operator-provided numeric private or loopback IPv4 address.
Python's `ssl` module must support TLS 1.3 and ALPN. A missing capability
raises `EdgeError("unsupported_capability")`.
The absolute identity directory must belong to the client with mode 0700.
It contains `ca.der`, the exact edge certificate `peer.der`, the client
certificate `cert.pem` and its `key.pem`. Each must be a private regular
file owned by the client with mode 0400 or 0600 and a single link.
Each request opens a fresh mutual TLS 1.3 connection. The client checks
`orion-edge.internal`, ALPN `orion.exec.v1`, the certificate pin and the
authenticated ready message before sending the token.

## Session limits and recovery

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
Cancellation cannot undo an effect. The optional encrypted journal can
recover completed output under the original live grant. Interrupted stdin
cannot resume from disk. See the [recovery procedure](../../docs/operations/edge-drain.md).

Run `just test-edge` from the checkout with Node 22.17+ and OpenSSL
installed for portable protocol and TLS tests. The
[live Python exercise](../../tests/integration/edge-node/preview_live.py)
requires the isolated Linux workflow.
