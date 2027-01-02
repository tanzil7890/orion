"""Cross-client Unix framing and private TLS tests. The Linux KVM workflow verifies real execution."""
import concurrent.futures
import json
import os
from pathlib import Path
import secrets
import socket
import ssl
import subprocess
import sys
import tempfile
import unittest
import uuid

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "sdk/python"))
from orion_edge import Client, EdgeError, PrivateClient
from remote_certs import generate_ingress


def read(sock, size):
    data = bytearray()
    while len(data) < size:
        chunk = sock.recv(size - len(data))
        assert chunk
        data.extend(chunk)
    return bytes(data)


def event(seq, kind, **data):
    return dict(sequence=seq, stream_id={"stdout": 1, "stderr": 2}.get(kind, 0),
                event=dict(type=kind, **data))


def exit_event(seq, out=0, err=0, code=0, reason="exited"):
    return event(seq, "exit", code=code, signal=None, reason=reason, started_ms=10,
                 ended_ms=11, duration_us=1000, stdout_bytes=out, stderr_bytes=err)


def script():
    started = event(1, "status", state="started")
    yield "start", 1, 0, [started]
    yield "stdin", 2, 1, [event(2, "stdout", data="λ"), exit_event(3, out=2)]
    yield "start", 1, 0, [started, event(2, "stderr", data="bad"), exit_event(3, err=3, code=1)]
    yield "start", 1, 0, [started, event(2, "stdout", data="a"*16)]
    yield "resume", 2, 2, [event(3, "stdout", data="b"*16), exit_event(4, out=32)]
    yield "start", 1, 0, [started]
    yield "stdin", 2, 1, []
    yield "heartbeat", 3, 1, []
    yield "window_update", 4, 1, []
    yield "cancel", 5, 1, [exit_event(2, code=None, reason="cancelled")]
    # A dropped reply must never prompt either client to send another Start.
    yield "start", 1, 0, None
    yield "resume", 1, 0, [started, event(2, "stdout", data="1"), exit_event(3, out=1)]
    yield "start", 1, 0, dict(error="unavailable", retry_after_ms=100)
    yield "start", 1, 0, dict(error="precondition_failed", retry_after_ms=None)
    yield "start", 1, 0, [started, event(3, "stdout", data="gap")]
    yield "start", 1, 0, [started, event(2, "stderr", data="x"*17)]
    yield "start", 1, 0, [started, exit_event(2), event(3, "stderr", data="late")]
    yield "start", 1, 0, bytes.fromhex("00002001")
    yield "start", 1, 0, "sensitive"


def serve(listener, token):
    ids = set()
    for kind, seq, ack, reply in script():
        conn, _ = listener.accept()
        with conn:
            conn.settimeout(3)
            size = int.from_bytes(read(conn, 4), "big")
            assert 1 <= size <= 8192
            request = json.loads(read(conn, size))
            assert request.keys() == {"token", "frame"} and request["token"] == token
            frame = request["frame"]
            assert frame["version"] == 1 and frame["event"]["type"] == kind
            assert (frame["sequence"], frame["ack_sequence"]) == (seq, ack)
            if kind == "start":
                current = frame["exec_id"], frame["resume_token"]
                assert current[0].startswith("req_") and uuid.UUID(current[0][4:]).version == 7
                assert len(current[1]) == 64 and bytes.fromhex(current[1]).hex() == current[1]
                assert current[0] not in ids
                ids.add(current[0])
            assert current == (frame["exec_id"], frame["resume_token"])
            if reply is None:
                continue
            if isinstance(reply, list):
                reply = dict(batch=dict(version=1, exec_id=current[0], next_sequence=seq+1,
                                        frames=reply))
            elif reply == "sensitive":
                reply = dict(error=token + current[1])
            if isinstance(reply, bytes):
                conn.sendall(reply)
            else:
                data = json.dumps(reply, ensure_ascii=False).encode()
                header = len(data).to_bytes(4, "big")
                conn.sendall(header[:2])
                conn.sendall(header[2:] + data[:3])
                conn.sendall(data[3:])


class Preview(unittest.TestCase):
    def test_live_requires_isolation_and_assertions(self):
        live = Path(__file__).with_name("preview_live.py")
        modes = [["-O"]]
        if os.geteuid() != 60977:
            modes.append([])
        for flags in modes:
            result = subprocess.run([sys.executable, "-I", *flags, live, "begin"],
                                    input=b"", capture_output=True, timeout=5)
            self.assertEqual(result.returncode, 1)
            self.assertEqual(result.stdout, b"")
            self.assertEqual(result.stderr, b"isolated preview client required\n")

    def exercise_python(self, path, token):
        def make(p):
            return Client(p, token, edge_uid=os.geteuid())

        client = make(path)
        self.assertNotIn(token, repr(client))
        with self.assertRaisesRegex(EdgeError, "forbidden"):
            make(path.with_name("link")).execute("read")
        with self.assertRaisesRegex(EdgeError, "invalid_argument"):
            client.execute("echo", "λ"*65)
        self.assertEqual(client.execute("echo", "λ")["stdout"], "λ")
        failed = client.execute("fail")
        self.assertEqual((failed["stderr"], failed["exit_code"]), ("bad", 1))
        call = client.session()
        first = call.start("identity", window=16)
        self.assertEqual(first["frames"][1]["event"]["data"], "a"*16)
        second = make(path).session(call.cursor()).resume()
        self.assertEqual(second["frames"][0]["event"]["data"], "b"*16)
        call = client.session()
        call.start("echo")
        call.stdin("a")
        call.heartbeat()
        call.window_update(32)
        self.assertEqual(call.cancel()["frames"][0]["event"]["reason"], "cancelled")
        call = client.session()
        with self.assertRaisesRegex(EdgeError, "outcome_unknown"):
            call.start("increment")
        self.assertEqual(call.resume()["frames"][1]["event"]["data"], "1")
        with self.assertRaises(EdgeError) as error:
            client.execute("read")
        self.assertEqual((error.exception.code, error.exception.retry_after_ms), ("unavailable", 100))
        with self.assertRaisesRegex(EdgeError, "precondition_failed"):
            client.execute("read")
        for _ in range(5):
            with self.assertRaisesRegex(EdgeError, "^invalid_response$"):
                client.execute("read")

    def exercise_typescript(self, path, token):
        script_file = Path(__file__).with_name("preview_test.mts")
        subprocess.run(["node", "--experimental-strip-types", script_file, path],
                       input=token.encode(), check=True, timeout=15)

    def test_private_client_endpoints(self):
        for address, port in [("localhost", 443), ("0.0.0.0", 443), ("8.8.8.8", 443),
                              ("::1", 443), ("169.254.169.254", 443), ("10.0.0.1", 0)]:
            with self.assertRaisesRegex(EdgeError, "^invalid_argument$"):
                PrivateClient(address, port, "aa", identity="/")

    def test_private_client_trust_before_request(self):
        with tempfile.TemporaryDirectory(dir=Path("/tmp").resolve()) as tmp, socket.socket() as listener:
            root = Path(tmp)
            folder, server = root / "client", root / "ingress"
            token = secrets.token_hex(32)
            listener.bind(("127.0.0.1", 0))
            listener.listen(1)
            listener.settimeout(4)

            def connect():
                return PrivateClient(*listener.getsockname(), token, identity=folder)

            if not (ssl.HAS_TLSv1_3 and ssl.HAS_ALPN):
                with self.assertRaisesRegex(EdgeError, "^unsupported_capability$"):
                    connect()
                return
            generate_ingress(root)
            (folder / "key.pem").chmod(0o640)
            with self.assertRaisesRegex(EdgeError, "^forbidden$"):
                connect()
            (folder / "key.pem").chmod(0o600)
            client = connect()
            (folder / "peer.der").write_bytes((folder / "cert.der").read_bytes())
            wrong_pin = connect()
            (server / "cert.pem").write_text(ssl.DER_cert_to_PEM_cert((server / "cert.der").read_bytes()))
            subprocess.run(["openssl", "pkey", "-inform", "DER", "-in", server / "key.der",
                            "-out", server / "key.pem"], check=True, umask=0o077, timeout=5)
            tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
            tls.minimum_version = ssl.TLSVersion.TLSv1_3
            tls.load_cert_chain(server / "cert.pem", server / "key.pem")
            tls.load_verify_locations(cadata=(server / "ca.der").read_bytes())
            tls.verify_mode = ssl.CERT_REQUIRED

            def probe():
                for mode in ("pin", "alpn", "ready", "disconnect", "valid"):
                    tls.set_alpn_protocols(["orion.route.v1" if mode == "alpn" else "orion.exec.v1"])
                    incoming, _ = listener.accept()
                    with incoming:
                        incoming.settimeout(3)
                        with tls.wrap_socket(incoming, server_side=True) as stream:
                            self.assertEqual(stream.getpeercert(True), (folder / "cert.der").read_bytes())
                            if mode == "disconnect":
                                stream.sendall(b"orion.exec")
                                continue
                            if mode != "valid":
                                if mode == "ready":
                                    stream.sendall(b"orion.exec.v1 bogus")
                                self.assertFalse(stream.recv(1))
                                continue
                            stream.sendall(b"orion.exec.v1 ready")
                            data = json.loads(read(stream, int.from_bytes(read(stream, 4), "big")))
                            self.assertEqual(data["token"], token)
                            self.assertEqual(data["frame"]["event"]["component"], "read")
                            raw = json.dumps(dict(error="unavailable", retry_after_ms=100)).encode()
                            stream.sendall(len(raw).to_bytes(4, "big") + raw)

            with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
                job = pool.submit(probe)
                for untrusted in (wrong_pin, client, client):
                    with self.assertRaisesRegex(EdgeError, "^forbidden$"):
                        untrusted.execute("read")
                with self.assertRaisesRegex(EdgeError, "^unavailable$") as closed:
                    client.execute("read")
                self.assertIsNone(closed.exception.retry_after_ms)
                with self.assertRaisesRegex(EdgeError, "^unavailable$") as err:
                    client.execute("read")
                self.assertEqual(err.exception.retry_after_ms, 100)
                job.result(timeout=5)

    def test_both_clients(self):
        for exercise in (self.exercise_python, self.exercise_typescript):
            with self.subTest(lang=exercise.__name__), tempfile.TemporaryDirectory(
                    dir=Path("/tmp").resolve()) as root, socket.socket(socket.AF_UNIX) as listener:
                token = secrets.token_hex(128)
                path = Path(root) / "exec.sock"
                listener.bind(str(path))
                path.chmod(0o660)
                path.with_name("link").symlink_to(path)
                listener.listen(2)
                listener.settimeout(4)
                with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
                    job = pool.submit(serve, listener, token)
                    exercise(path, token)
                    job.result(timeout=5)


if __name__ == "__main__":
    unittest.main()
