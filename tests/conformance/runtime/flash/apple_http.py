"""Single-user loopback transport for trusted, disposable Apple Flash invocations."""
from dataclasses import dataclass, field
import hmac
from http import HTTPStatus
import json
import os
import re
import signal
import socket
import subprocess
from time import monotonic

from build import require

MODE = "flash-apple"
MAX_HEAD = 8192
READ_SECONDS = 5


@dataclass(frozen=True)
class Settings:
    port: int
    project: str
    authorization: bytes = field(repr=False)

    @classmethod
    def load(cls):
        # Never pass the service credential to build tools or workers.
        token = os.environ.pop("ORION__CONTROL__TOKEN", "")
        project = os.environ.pop("ORION__CONTROL__PROJECT_ID", "")
        addr = os.environ.pop("ORION__CONTROL__LISTEN_ADDR", "127.0.0.1:8081")
        require(os.environ.pop("ORION__ENVIRONMENT", "development") == "development"
                and not any(k.startswith("ORION__") for k in os.environ),
                "Only the local development settings are supported")
        require(re.fullmatch(r"[a-zA-Z0-9_-]{32,128}", token),
                "Set ORION__CONTROL__TOKEN to a fresh random URL-safe token of 32–128 characters")
        require(re.fullmatch(r"prj_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-"
                             r"[89ab][0-9a-f]{3}-[0-9a-f]{12}", project),
                "Set ORION__CONTROL__PROJECT_ID to a canonical Orion project ID")
        match = re.fullmatch(r"127\.0\.0\.1:(0|[1-9][0-9]{0,4})", addr)
        require(match and int(match[1]) <= 65535, "Use 127.0.0.1 and a valid port")
        return cls(int(match[1]), project, b"Bearer " + token.encode("ascii"))


class Refusal(Exception):
    pass


def check(ok, status=400, code="invalid_argument"):
    if not ok:
        raise Refusal(status, code)


def request(conn, config, authority, invoke):
    # Accept one explicit, fixed-length HTTP/1.1 request per connection. The
    # absolute deadline includes the body even if a writer sends one byte at a time.
    deadline = monotonic() + READ_SECONDS

    def read(limit):
        remaining = deadline - monotonic()
        if remaining <= 0:
            raise TimeoutError
        conn.settimeout(remaining)
        chunk = conn.recv(limit)
        # The process can be descheduled while the final bytes arrive.
        if monotonic() >= deadline:
            raise TimeoutError
        check(chunk)
        return chunk

    raw = bytearray()
    while b"\r\n\r\n" not in raw:
        check(len(raw) < MAX_HEAD, 431, "headers_too_large")
        raw.extend(read(MAX_HEAD - len(raw)))
    head, data = bytes(raw).split(b"\r\n\r\n", 1)
    line, *fields = head.split(b"\r\n")
    headers = {}
    for header in fields:
        match = re.fullmatch(rb"([A-Za-z0-9-]{1,64}): *([ -~]*)", header)
        check(match)
        key = match[1].lower()
        check(key not in headers and key in {
            b"host", b"authorization", b"content-type", b"content-length",
            b"orion-argument", b"accept", b"accept-encoding", b"user-agent", b"connection",
        })
        headers[key] = match[2]

    check(headers.get(b"host") == authority)
    check(hmac.compare_digest(headers.get(b"authorization", b""), config.authorization),
          401, "unauthenticated")
    if line == b"GET /health/ready HTTP/1.1":
        check(not data and headers.get(b"content-length", b"0") == b"0")
        return {"mode": MODE, "status": "ok"}
    check(line == f"POST /dev/v1/projects/{config.project}/flash/run HTTP/1.1".encode(),
          404, "not_found")
    check(headers.get(b"content-type") == b"application/wasm", 415, "unsupported_media_type")
    size = headers.get(b"content-length", b"")
    check(re.fullmatch(rb"[1-9][0-9]{0,9}", size))
    length = int(size)
    check(length <= 2048, 413, "payload_too_large")
    check(8 <= length and len(data) <= length)
    value = headers.get(b"orion-argument", b"")
    check(re.fullmatch(rb"0|-?[1-9][0-9]{0,9}", value) and -(2**31) <= int(value) < 2**31)
    while len(data) < length:
        data += read(length - len(data))

    try:
        output = invoke(int(value), data)
    except subprocess.TimeoutExpired:
        raise Refusal(504, "deadline_exceeded") from None
    except (OSError, subprocess.SubprocessError, SystemExit):
        raise Refusal(503, "unavailable") from None
    check(output is not None, 422, "module_rejected")
    return {"mode": MODE, "result": int(output)}


def exchange(conn, config, authority, invoke):
    try:
        body = request(conn, config, authority, invoke)
        status = 200
    except Refusal as error:
        status, code = error.args
        body = {"error": code}
    except TimeoutError:
        status, body = 408, {"error": "deadline_exceeded"}
    reply = json.dumps(body).encode("ascii")
    challenge = "WWW-Authenticate: Bearer\r\n" if status == 401 else ""
    header = (f"HTTP/1.1 {status} {HTTPStatus(status).phrase}\r\n{challenge}"
              f"Connection: close\r\nContent-Length: {len(reply)}\r\n"
              "Cache-Control: no-store\r\nContent-Type: application/json\r\n\r\n")
    conn.settimeout(1)
    conn.sendall(header.encode("ascii") + reply)


def serve(config, invoke):
    # Serialize guests, bound the backlog, and drain the active call on exit.
    stopping = False

    def stop(*_):
        nonlocal stopping
        stopping = True

    with socket.socket() as server:
        server.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
        server.bind(("127.0.0.1", config.port))
        authority = "127.0.0.1:" + str(server.getsockname()[1])
        signal.signal(signal.SIGINT, stop)
        signal.signal(signal.SIGTERM, stop)
        server.listen(4)
        server.settimeout(0.25)
        print(json.dumps({"mode": MODE, "listen": authority}), flush=True)
        while not stopping:
            try:
                conn, peer = server.accept()
            except TimeoutError:
                continue
            with conn:
                if not stopping and peer[0] == "127.0.0.1":
                    try:
                        exchange(conn, config, authority.encode("ascii"), invoke)
                    except OSError:
                        # A disconnected caller cannot induce retries or response logging.
                        pass
