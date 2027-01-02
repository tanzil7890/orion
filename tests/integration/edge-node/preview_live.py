"""Unprivileged client of the private KVM qualification. Both pipes are private."""
import json
import os
from pathlib import Path
import sys

if __name__ == "__main__" and (not __debug__ or os.geteuid() != 60977):
    raise SystemExit("isolated preview client required")

sys.path.insert(0, str(Path(__file__).resolve().parent))
from orion_edge import Client, EdgeError, PrivateClient


def read(client, component, expected):
    result = client.execute(component)
    assert result["exit_code"] == 0 and not result["stderr"]
    assert result["stdout"] == expected


def run(action, client, data):
    if action in ("drained", "revoked"):
        try:
            client.execute("read")
        except EdgeError as error:
            if action == "drained":
                assert error.code == "unavailable" and 0 < error.retry_after_ms <= 10000
            else:
                assert error.code == "forbidden"
            return True
        raise AssertionError("unavailable route admitted a new call")
    if action == "begin":
        assert len(data) == 32
        read(client, "read", "1")
        echo = client.execute("echo", data="edge")
        assert (echo["stdout"], echo["stderr"], echo["exit_code"]) == ("edge", "", 0)
        failure = client.execute("fail")
        assert failure["stderr"] == "component failed\n" and not failure["stdout"]
        assert failure["exit_code"] == 1
        pending = client.session()
        pending.start("echo")
        cancelled = pending.cancel()["frames"][-1]["event"]
        assert cancelled["type"] == "exit" and cancelled["reason"] == "cancelled"
        pending = client.session()
        first = pending.start("identity", window=16)["frames"]
        assert len(first) == 2 and first[0]["event"]["type"] == "status"
        assert first[1]["event"] == {"type": "stdout", "data": data[:16]}
        assert pending.ack_sequence == 2
        return [pending.cursor(), data]
    if action == "finish":
        cursor, identity = data
        rest = client.session(cursor).resume()["frames"]
        assert [f["sequence"] for f in rest] == [3, 4]
        assert rest[0]["event"] == {"type": "stdout", "data": identity[16:]}
        terminal = rest[1]["event"]
        assert terminal["type"] == "exit" and terminal["code"] == 0
        assert terminal["stdout_bytes"] == 32 and terminal["stderr_bytes"] == 0
    elif action == "fresh":
        identity = data
    else:
        raise AssertionError("unknown client check")
    read(client, "identity", identity)
    read(client, "read", "1")
    return True


if __name__ == "__main__":
    token, data = json.loads(sys.stdin.buffer.read(8193))
    action = sys.argv[1]
    if action == "remote":
        client = PrivateClient("10.77.0.2", 9444, token, identity="/run/orion-flash-config/tls/client")
        action = "finish"
    else:
        client = Client("/run/orion-edge/exec.sock", token, edge_uid=60976)
    json.dump(run(action, client, data), sys.stdout)
