"""Internal Orion v1 client for the private edge. See README.md."""
import ipaddress
import json
import os
from pathlib import Path
import re
import secrets
import socket
import ssl
import stat
import struct
import time
import uuid

_MAX = 8192
_COMPONENTS = ("read", "identity", "increment", "fail", "echo")
_CODES = frozenset("""
    invalid_argument not_found conflict unsupported_capability resource_exhausted
    deadline_exceeded outcome_unknown unavailable internal cancelled idempotency_key_reused
    precondition_failed unauthenticated forbidden stale_fence incompatible_template
    payload_too_large method_not_allowed unsupported_media_type
""".split())


class EdgeError(Exception):
    """Safe code and optional retry hint. A transport failure can hide an effect."""

    def __init__(self, code, retry_after_ms=None):
        super().__init__(code)
        self.code, self.retry_after_ms = code, retry_after_ms


def _check(condition, code="invalid_response"):
    if not condition:
        raise EdgeError(code)


def _int(value, low=0, high=2**32-1):
    return type(value) is int and low <= value <= high


def _size(text):
    if isinstance(text, str) and len(text) <= 256:
        try:
            return len(text.encode())
        except UnicodeError:
            pass
    return -1


def _request_id():
    # UUIDv7 with fresh entropy even when multiple sessions start in one ms.
    value = ((time.time_ns() // 1_000_000) << 80 | 7 << 76 | secrets.randbits(12) << 64
             | 2 << 62 | secrets.randbits(62))
    return "req_" + str(uuid.UUID(int=value))


def _socket_id(path, uid):
    # Check every component. A sticky temporary root may contain a private subdirectory.
    for parent in reversed(path.parents):
        st = parent.lstat()
        _check(stat.S_ISDIR(st.st_mode) and st.st_uid in (0, uid), "forbidden")
        if parent == path.parent:
            _check(st.st_mode & 0o027 == 0, "forbidden")
        elif st.st_mode & 0o022:
            _check(st.st_uid == 0 and st.st_mode & stat.S_ISVTX, "forbidden")
    st = path.lstat()
    _check(stat.S_ISSOCK(st.st_mode) and st.st_uid == uid and st.st_mode & 0o007 == 0,
           "forbidden")
    return st.st_dev, st.st_ino


def _read(sock, count, deadline, eof="outcome_unknown"):
    data = bytearray()
    while len(data) < count:
        sock.settimeout(max(0, deadline - time.monotonic()))
        chunk = sock.recv(count - len(data))
        _check(chunk, eof)
        data.extend(chunk)
    return bytes(data)


def _decode(raw):
    try:
        reply = json.loads(raw.decode())
    except (ValueError, RecursionError):
        raise EdgeError("invalid_response") from None
    _check(isinstance(reply, dict))
    if "error" in reply:
        code, delay = reply["error"], reply.get("retry_after_ms")
        _check(isinstance(code, str) and code in _CODES and (delay is None or _int(delay)))
        raise EdgeError(code, delay)
    _check(reply.keys() == {"batch"} and isinstance(reply["batch"], dict))
    return reply["batch"]


def _validate(batch, exec_id, sequence, ack):
    _check(batch.get("exec_id") == exec_id and _int(batch.get("version"), 1, 1)
           and _int(batch.get("next_sequence"), sequence + 1, 4097)
           and isinstance(batch.get("frames"), list))
    _check(ack != 0 or batch["frames"])
    remaining = 256
    for index, row in enumerate(batch["frames"]):
        ack += 1
        _check(isinstance(row, dict) and _int(row.get("sequence"), ack, ack)
               and isinstance(row.get("event"), dict))
        event = row["event"]
        kind = event.get("type")
        _check(isinstance(kind, str) and ((ack == 1) == (kind == "status")))
        stream = {"stdout": 1, "stderr": 2}.get(kind, 0)
        _check(_int(row.get("stream_id"), stream, stream))
        if stream:
            n = _size(event.get("data"))
            _check(1 <= n <= min(16, remaining))
            remaining -= n
        elif kind == "status":
            _check(event.get("state") == "started")
        elif kind == "exit":
            _check(index + 1 == len(batch["frames"]) and "code" in event
                   and "signal" in event and event["signal"] is None)
            reason = event.get("reason")
            _check(isinstance(reason, str) and (
                reason == "exited" and _int(event.get("code"), 0, 1)
                or reason in _CODES and event.get("code") is None))
            _check(all(_int(event.get(k), 0, 2**53-1) for k in
                       ("started_ms", "ended_ms", "duration_us", "stdout_bytes", "stderr_bytes")))
        else:
            raise EdgeError("invalid_response")
    return ack


class _Calls:
    def __init__(self, token):
        _check(isinstance(token, str) and 0 < len(token) <= 3072
               and re.fullmatch(r"[a-f0-9]+", token), "invalid_argument")
        self._token = token

    def _payload(self, frame):
        raw = json.dumps({"token": self._token, "frame": frame},
                         separators=(",", ":"), ensure_ascii=False).encode()
        _check(len(raw) <= _MAX, "payload_too_large")
        return struct.pack(">I", len(raw)) + raw

    def session(self, cursor=None):
        """Create a fresh operation or reattach to a private cursor."""
        return Session(self, cursor)

    def execute(self, component, data=None, *, timeout_ms=500, limit=256):
        """Complete a one-shot call. Use session() when an interrupted call must resume."""
        _check((component == "echo" and 1 <= _size(data) <= 128)
               or (component != "echo" and data is None), "invalid_argument")
        call = self.session()
        frames = call.start(component, timeout_ms, limit)["frames"]
        if data is not None and frames[-1]["event"]["type"] != "exit":
            frames += call.stdin(data, end=True)["frames"]
        _check(frames and frames[-1]["event"]["type"] == "exit")
        result = {"exit": frames[-1]["event"], "exit_code": frames[-1]["event"]["code"]}
        for name in ("stdout", "stderr"):
            value = "".join(f["event"]["data"] for f in frames if f["event"]["type"] == name)
            _check(_size(value) == result["exit"][name + "_bytes"])
            result[name] = value
        return result


def _receive(sock, deadline):
    size = int.from_bytes(_read(sock, 4, deadline), "big")
    _check(0 < size <= _MAX)
    return _decode(_read(sock, size, deadline))


class Client(_Calls):
    """Use the authenticated socket owner. No automatic retry after uncertain delivery."""

    def __init__(self, path, token, *, edge_uid=60976):
        super().__init__(token)
        self._path = Path(path)
        _check(self._path.is_absolute() and ".." not in self._path.parts and _int(edge_uid),
               "invalid_argument")
        self._uid = edge_uid

    def _exchange(self, frame):
        raw = self._payload(frame)
        deadline, sent = time.monotonic() + 4, False
        try:
            inode = _socket_id(self._path, self._uid)
            with socket.socket(socket.AF_UNIX) as sock:
                sock.settimeout(max(0, deadline - time.monotonic()))
                sock.connect(os.fspath(self._path))
                _check(_socket_id(self._path, self._uid) == inode, "forbidden")
                if hasattr(socket, "SO_PEERCRED"):
                    cred = sock.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12)
                    _check(struct.unpack("iII", cred)[1] == self._uid, "forbidden")
                sent = True
                sock.sendall(raw)
                return _receive(sock, deadline)
        except OSError:
            raise EdgeError("outcome_unknown" if sent else "unavailable") from None


class PrivateClient(_Calls):
    """Operator-enrolled TLS edge. Accept no addresses or trust roots from a route."""

    def __init__(self, address, port, token, *, identity):
        super().__init__(token)
        try:
            ip = ipaddress.IPv4Address(address)
        except ipaddress.AddressValueError:
            raise EdgeError("invalid_argument") from None
        _check(str(ip) == address and _int(port, 1, 65535) and any(
            ip in ipaddress.IPv4Network(cidr) for cidr in
            ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16", "127.0.0.0/8")),
            "invalid_argument")
        _check(ssl.HAS_TLSv1_3 and ssl.HAS_ALPN, "unsupported_capability")
        self._peer = (address, port)
        root = Path(identity)
        _check(root.is_absolute() and ".." not in root.parts, "forbidden")
        try:
            for parent in (*reversed(root.parents), root):
                st = parent.lstat()
                _check(stat.S_ISDIR(st.st_mode) and st.st_uid in (0, os.geteuid()), "forbidden")
                if st.st_mode & 0o022:
                    _check(st.st_uid == 0 and st.st_mode & stat.S_ISVTX, "forbidden")
            _check(st.st_uid == os.geteuid() and stat.S_IMODE(st.st_mode) == 0o700, "forbidden")
            for name in ("ca.der", "peer.der", "cert.pem", "key.pem"):
                st = (root / name).lstat()
                _check(stat.S_ISREG(st.st_mode) and st.st_uid == os.geteuid() and st.st_nlink == 1
                       and stat.S_IMODE(st.st_mode) in (0o400, 0o600)
                       and 0 < st.st_size <= 16384, "forbidden")
            self._pin = (root / "peer.der").read_bytes()
            context = ssl.SSLContext(ssl.PROTOCOL_TLS_CLIENT)
            context.minimum_version = context.maximum_version = ssl.TLSVersion.TLSv1_3
            context.set_alpn_protocols(["orion.exec.v1"])
            context.load_verify_locations(cadata=(root / "ca.der").read_bytes())
            context.load_cert_chain(root / "cert.pem", root / "key.pem", password=b"")
            self._tls = context
        except (OSError, ValueError):
            raise EdgeError("forbidden") from None

    def _exchange(self, frame):
        raw = self._payload(frame)
        deadline, sent = time.monotonic() + 5, False
        try:
            with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as tcp:
                tcp.settimeout(1)
                tcp.connect(self._peer)
                with self._tls.wrap_socket(tcp, server_hostname="orion-edge.internal") as sock:
                    _check(sock.selected_alpn_protocol() == "orion.exec.v1"
                           and sock.getpeercert(binary_form=True) == self._pin, "forbidden")
                    ready = b"orion.exec.v1 ready"
                    _check(_read(sock, len(ready), deadline, "unavailable") == ready, "forbidden")
                    _check(time.monotonic() < deadline, "unavailable")
                    sock.settimeout(max(0, deadline - time.monotonic()))
                    sent = True
                    sock.sendall(raw)
                    return _receive(sock, deadline)
        except ssl.SSLCertVerificationError:
            raise EdgeError("forbidden") from None
        except OSError:
            raise EdgeError("outcome_unknown" if sent else "unavailable") from None


class Session:
    """One sequential frame producer. Each next request acknowledges the previous batch."""

    def __init__(self, client, cursor):
        self._client = client
        self._started = cursor is not None
        self._ended = False
        if cursor is None:
            cursor = dict(exec_id=_request_id(), resume_token=secrets.token_hex(32),
                          sequence=1, ack_sequence=0)
        _check(isinstance(cursor, dict)
               and isinstance(cursor.get("exec_id"), str)
               and re.fullmatch(r"req_[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}",
                                cursor["exec_id"])
               and isinstance(cursor.get("resume_token"), str)
               and re.fullmatch("[a-f0-9]{64}", cursor["resume_token"])
               and cursor["resume_token"] != "0" * 64
               and _int(cursor.get("sequence"), 1, 4096) and _int(cursor.get("ack_sequence")),
               "invalid_argument")
        self.exec_id, self._secret = cursor["exec_id"], cursor["resume_token"]
        self._sequence, self.ack_sequence = cursor["sequence"], cursor["ack_sequence"]

    def cursor(self):
        """Sensitive reconnect credentials. Do not log or expose them to other principals."""
        return dict(exec_id=self.exec_id, resume_token=self._secret,
                    sequence=self._sequence, ack_sequence=self.ack_sequence)

    def _send(self, kind, **args):
        _check(not self._ended and self._started != (kind == "start"), "conflict")
        if "window" in args:
            _check(_int(args["window"], 0, 256), "invalid_argument")
        self._started = True
        batch = self._client._exchange(dict(version=1, **self.cursor(), event=dict(type=kind, **args)))
        self.ack_sequence = _validate(batch, self.exec_id, self._sequence, self.ack_sequence)
        self._sequence = batch["next_sequence"]
        self._ended = kind == "close" or any(f["event"]["type"] == "exit" for f in batch["frames"])
        return batch

    def start(self, component, timeout_ms=500, limit=256, window=256):
        _check(component in _COMPONENTS and _int(timeout_ms, 10, 3000) and _int(limit, 1, 256),
               "invalid_argument")
        return self._send("start", component=component, timeout_ms=timeout_ms,
                          limit=limit, window=window)

    def stdin(self, data, end=False):
        _check(0 <= _size(data) <= 128 and type(end) is bool and (data or end), "invalid_argument")
        return self._send("stdin", data=data, end=end)

    def window_update(self, window=256):
        return self._send("window_update", window=window)

    def resume(self, window=256):
        return self._send("resume", window=window)

    def heartbeat(self):
        return self._send("heartbeat")

    def cancel(self):
        return self._send("cancel")

    def close(self):
        return self._send("close")
