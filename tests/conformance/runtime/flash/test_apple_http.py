"""Portable protocol refusal tests. --live additionally requires real Apple virtualization."""
import contextlib
import http.client
import io
import json
import os
from pathlib import Path
import secrets
import signal
import socket
import subprocess as sp
import sys
import tempfile
import time
import unittest
from unittest.mock import Mock, patch

import apple
import apple_http as api
import test_apple_vm as wasm

PROJECT = "prj_018f7465-04d4-7000-8000-000000000001"
PATH = f"/dev/v1/projects/{PROJECT}/flash/run"
TOKEN = secrets.token_hex(32)
ENV = {"ORION__CONTROL__TOKEN": TOKEN, "ORION__CONTROL__PROJECT_ID": PROJECT,
       "ORION__CONTROL__LISTEN_ADDR": "127.0.0.1:0"}


def settings(**overrides):
    with patch.dict(os.environ, dict(ENV, **overrides), clear=True):
        return api.Settings.load()


class Protocol(unittest.TestCase):
    def test_only_explicit_private_credentials_and_loopback(self):
        with patch.dict(os.environ, ENV, clear=True):
            config = api.Settings.load()
            self.assertFalse(TOKEN in repr(config))
            self.assertNotIn("ORION__CONTROL__TOKEN", os.environ)
        for key, value in [
            ("ORION__CONTROL__TOKEN", ""), ("ORION__CONTROL__TOKEN", "a"*31),
            ("ORION__CONTROL__TOKEN", "a"*129), ("ORION__CONTROL__TOKEN", TOKEN+"\r"),
            ("ORION__CONTROL__PROJECT_ID", ""), ("ORION__CONTROL__PROJECT_ID", PROJECT.upper()),
            ("ORION__CONTROL__PROJECT_ID", PROJECT.replace("7000", "4000")),
            ("ORION__CONTROL__LISTEN_ADDR", "0.0.0.0:8081"),
            ("ORION__CONTROL__LISTEN_ADDR", "127.0.0.1:65536"),
            ("ORION__CONTROL__LISTEN_ADDR", "localhost:8081"),
            ("ORION__CONTROL__RUNTIME", "fake"), ("ORION__ENVIRONMENT", "production"),
        ]:
            with self.subTest(key=key), self.assertRaises(SystemExit):
                settings(**{key: value})

    def test_refuse_missing_hardware_before_build_or_bind(self):
        with patch.dict(os.environ, ENV, clear=True), patch.object(apple.sys, "argv", ["apple.py", "serve"]), \
                patch.object(apple.resource, "setrlimit"), patch.object(apple, "native", return_value=False), \
                patch.object(apple, "stage") as build, patch.object(api, "serve") as serve:
            with self.assertRaisesRegex(SystemExit, "No hardware"):
                apple.main()
            build.assert_not_called()
            serve.assert_not_called()

    def test_failed_startup_does_not_listen_or_leave_a_worker_copy(self):
        args = Mock(mode="serve", cache=None)
        with patch.object(apple, "stage"), patch.object(apple, "build_guest"), \
                patch.object(apple, "build_host") as build, patch.object(api, "serve") as serve, \
                patch.object(apple, "launch", side_effect=SystemExit("refused")), \
                contextlib.redirect_stdout(io.StringIO()):
            with self.assertRaisesRegex(SystemExit, "refused"):
                apple.execute(args, True, b"")
            self.assertFalse(build.call_args.kwargs["private"].exists())
            serve.assert_not_called()

    def exchange(self, wire, status, invoke=None):
        refuse = Mock(side_effect=AssertionError("unexpected guest dispatch"))
        left, right = socket.socketpair()
        with left, right:
            left.settimeout(2)
            left.sendall(wire)
            left.shutdown(socket.SHUT_WR)
            api.exchange(right, settings(), b"127.0.0.1:8081", invoke or refuse)
            reply = http.client.HTTPResponse(left)
            reply.begin()
            self.assertEqual(reply.status, status)
            self.assertEqual(reply.getheader("Connection"), "close")
            self.assertEqual(reply.getheader("Cache-Control"), "no-store")
            body = reply.read()
            self.assertFalse(TOKEN.encode() in body)
            self.assertNotIn(wasm.DOUBLE, body)
            self.assertIn("error", json.loads(body))
            refuse.assert_not_called()

    def valid(self):
        return (f"POST {PATH} HTTP/1.1\r\nHost: 127.0.0.1:8081\r\nAuthorization: Bearer {TOKEN}\r\n"
                f"Content-Length: {len(wasm.DOUBLE)}\r\nOrion-Argument: 21\r\n"
                "Content-Type: application/wasm\r\n\r\n").encode() + wasm.DOUBLE

    def test_refuse_ambiguous_or_unauthorized_requests_before_launch(self):
        wire = self.valid()
        size = f"Content-Length: {len(wasm.DOUBLE)}".encode()
        for old, new, status in [
            (b"Bearer ", b"Basic ", 401), (TOKEN.encode(), b"x", 401),
            (b"Authorization:", b"Authorization: bad\r\nauthorization:", 400),
            (b"Host:", b"Origin: https://example.org\r\nHost:", 400),
            (b"127.0.0.1", b"example.org", 400),
            (b"POST", b"GET", 404), (b"/run ", b"/run?arg=42 ", 404),
            (PROJECT.encode(), PROJECT[:-1].encode()+b"2", 404),
            (b"application/wasm", b"text/plain", 415),
            (b"Content-Length:", b"Transfer-Encoding: chunked\r\nContent-Length:", 400),
            (b"Content-Length:", b"Content-Length: 39\r\ncontent-length:", 400),
            (b"Content-Length:", b"Content-Length: 2048\r\n ", 400),
            (size, b"Content-Length: 2049", 413),
            (size, b"Content-Length: 7", 400),
            (size, b"Content-Length: 039", 400),
            (b"Orion-Argument: 21", b"Orion-Argument: 2147483648", 400),
            (b"Orion-Argument: 21", b"Orion-Argument: -2147483649", 400),
            (b"Orion-Argument: 21", b"Orion-Argument: +21", 400),
            (b"Orion-Argument: 21", b"Orion-Argument: 21\0", 400),
        ]:
            with self.subTest(status=status):
                changed = wire.replace(old, new)
                self.assertTrue(changed != wire)
                self.exchange(changed, status)
        self.exchange(wire[:-1], 400)
        self.exchange(wire + wire, 400)
        self.exchange(b"A"*8192, 431)

    def test_absolute_read_deadline(self):
        # The body shares the original deadline even on a readable socket.
        with patch.object(api, "monotonic", side_effect=[10, 10, 11, 16]):
            self.exchange(self.valid()[:-1], 408)

    def test_complete_request_arriving_at_deadline_cannot_dispatch(self):
        with patch.object(api, "monotonic", side_effect=[10, 10, 15]):
            self.exchange(self.valid(), 408)

    def test_only_http_calls_drain_outside_the_terminal_signal_group(self):
        with patch.object(apple.resource, "setrlimit"), patch.object(apple.sp, "run") as run:
            run.return_value = sp.CompletedProcess([], 0, b"42\n", b"")
            for http in (False, True):
                apple.launch(Path("/host"), arg=21, data=wasm.DOUBLE, http_request=http)
                self.assertIs(run.call_args.kwargs["start_new_session"], http)
                self.assertEqual(run.call_args.kwargs["timeout"], 30)

    def test_worker_failure_never_becomes_a_guest_result(self):
        for failure, status in [(OSError(), 503), (SystemExit(), 503),
                                (sp.TimeoutExpired("host", 30), 504)]:
            call = Mock(side_effect=failure)
            self.exchange(self.valid(), status, call)
            call.assert_called_once_with(21, wasm.DOUBLE)
        with patch.object(apple.resource, "setrlimit"), patch.object(apple.sp, "run") as run:
            run.return_value = sp.CompletedProcess([], 1, b"", b"Flash refused module rejected\n")
            def call(arg, data):
                return apple.launch(Path("/host"), arg=arg, data=data, http_request=True)

            self.exchange(self.valid(), 422, call)
            self.assertEqual(set(run.call_args.kwargs["env"]), {"PATH", "TMPDIR"})
            run.return_value = sp.CompletedProcess([], 1, b"", b"Flash refused guest boot\n")
            self.exchange(self.valid(), 503, call)


def live():
    env = {k: v for k, v in os.environ.items() if not k.startswith("ORION__")}
    cmd = [sys.executable, "-u", wasm.LAUNCHER, "serve"]
    with tempfile.TemporaryDirectory() as tmp:
        log = Path(tmp) / "server.log"
        with log.open("wb") as output, sp.Popen(cmd, env=dict(env, **ENV), stdout=output,
                stderr=sp.STDOUT, start_new_session=True) as process:
            try:
                end = time.monotonic() + 180
                while True:
                    text = log.read_text(errors="replace")
                    if TOKEN in text:
                        raise AssertionError("credential was logged")
                    if process.poll() is not None or time.monotonic() >= end:
                        raise AssertionError("Apple HTTP startup failed\n" + text[-1500:])
                    if text.endswith("\n") and text.splitlines()[-1].startswith("{"):
                        info = json.loads(text.splitlines()[-1])
                        break
                    time.sleep(0.05)
                if "PASS Flash boot," not in text or info["mode"] != api.MODE:
                    raise AssertionError("server did not verify the signed VM at startup")
                host, port = info["listen"].split(":")
                if host != "127.0.0.1":
                    raise AssertionError("unexpected listen address")

                def call(module=None, arg=0, expected=200, **changes):
                    headers = {"Authorization": "Bearer "+TOKEN}
                    if module is not None:
                        headers.update({"Content-Type": "application/wasm", "Orion-Argument": str(arg)})
                    headers.update(changes)
                    conn = http.client.HTTPConnection(host, int(port), timeout=40)
                    try:
                        if module is None:
                            conn.request("GET", "/health/ready", headers=headers)
                        else:
                            conn.request("POST", PATH, module, headers)
                        reply = conn.getresponse()
                        data = json.loads(reply.read())
                        if reply.status != expected:
                            raise AssertionError(f"HTTP {reply.status}, expected {expected}")
                        return data
                    finally:
                        conn.close()

                if call() != {"mode": api.MODE, "status": "ok"}:
                    raise AssertionError("invalid readiness")
                call(expected=401, Authorization="Bearer incorrect")
                call(wasm.DOUBLE, 21, expected=401, Authorization="Bearer incorrect")
                call(wasm.DOUBLE, 21, expected=400, Origin="https://example.org")
                call(wasm.DOUBLE, 2**31, expected=400)
                call(bytes(2049), expected=413)
                for module, arg in [(wasm.IMPORT, 21), (bytes(8), 0), (wasm.LOOP, 1)]:
                    if call(module, arg, 422) != {"error": "module_rejected"}:
                        raise AssertionError("missing guest rejection")
                for module, arg, answer in [(wasm.DOUBLE, 21, 42), (wasm.DOUBLE, -7, -14),
                                            (wasm.DOUBLE, 0, 0), (wasm.LOOP, 0, 42),
                                            (wasm.ADD, -(2**31), -(2**31)),
                                            (wasm.ADD, 2**31-1, 2**31-1), (wasm.DOUBLE, 21, 42)]:
                    if call(module, arg) != {"mode": api.MODE, "result": answer}:
                        raise AssertionError("invalid guest result")
                # The server must hold the same checkout lock as the CLI.
                concurrent = sp.run([sys.executable, wasm.LAUNCHER, "verify"],
                                    env=env, capture_output=True, timeout=15)
                if concurrent.returncode != 1 or b"already active" not in concurrent.stderr:
                    raise AssertionError("checkout lock not enforced")
                process.terminate()
                if process.wait(timeout=5) != 0 or TOKEN in log.read_text(errors="replace"):
                    raise AssertionError("unsafe shutdown")
            finally:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGKILL)
    print("PASS authenticated Apple HTTP and 10 fresh VM calls including 3 guest refusals")


if __name__ == "__main__":
    hardware = sys.argv[1:] == ["--live"]
    if hardware:
        sys.argv.pop()
    suite = unittest.main(exit=not hardware)
    if not suite.result.wasSuccessful():
        raise SystemExit(1)
    live()
