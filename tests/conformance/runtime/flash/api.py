"""Real loopback HTTP -> node -> disposable KVM service on a clean hosted VM."""
from concurrent.futures import ThreadPoolExecutor
import hashlib
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import runpy
import secrets
import shutil
import subprocess
import sys
import time
import uuid

PROJECT = "prj_018f7465-04d4-7000-8000-000000000001"
BASE = "/v1/projects/" + PROJECT
BOXES = BASE + "/sandboxes"
SPEC = dict(profile="flash", image_or_template_ref="flash.v1",
            resource_limits=dict(cpu_millis=1000, memory_mib=384),
            required_capabilities=["script", "template_rewind", "template_clone"])
CONFIG = Path("/run/orion-flash-config")
SYSTEM = Path("/run/systemd/system")
API = "orion-flash-control.service"
A, B = "orion-flash@a.service", "orion-flash@b.service"
TOKEN = secrets.token_hex(32)
ROOT = Path("/run/orion-flash-test")


def run(*args, check=True):
    return subprocess.run(args, check=check, text=True, timeout=20,
                          stdout=subprocess.PIPE).stdout.strip()


def ctl(*args, **kwargs):
    return run("systemctl", *args, **kwargs)


def wait(test, timeout=12):
    deadline = time.monotonic() + timeout
    while True:
        try:
            if test():
                return
        except ConnectionError:
            pass
        if time.monotonic() > deadline:
            raise TimeoutError("Flash qualification did not converge")
        time.sleep(.025)


def install():
    assert os.geteuid() == 0 and os.getenv("ORION_DISPOSABLE") == "github-hosted"
    assert not Path("/run/orion-flash").exists() and (ROOT / "probe").is_file()
    for unit in (API, A, B):
        assert ctl("show", unit, "-p", "LoadState", "--value") == "not-found"
    CONFIG.mkdir(mode=0o755)
    (ROOT / "control").mkdir()
    run("groupadd", "-g", "60970", "orion-flash")
    for uid, name in enumerate(["node", "a", "b"], 60970):
        run("useradd", "-M", "-u", str(uid), "-g", "orion-flash",
            "-s", "/usr/sbin/nologin", "orion-flash-" + name)
    run("install", "-m", "0555", "target/debug/orion-control", CONFIG / "orion-control")
    identity = CONFIG / "identity"
    identity.touch(mode=0o600, exist_ok=False)
    identity.write_text("ORION__ENVIRONMENT=development\nORION__CONTROL__RUNTIME=flash\n"
                        "ORION__CONTROL__LISTEN_ADDR=127.0.0.1:18727\n"
                        f"ORION__CONTROL__PROJECT_ID={PROJECT}\nORION__CONTROL__TOKEN={TOKEN}\n")
    for unit in (API, "orion-flash@.service"):
        shutil.copyfile(Path("deploy/systemd") / unit, SYSTEM / unit)
    run("apparmor_parser", "-a", "deploy/systemd/orion-flash.apparmor")
    assert "orion-flash (enforce)" in Path("/sys/kernel/security/apparmor/profiles").read_text().splitlines()
    ctl("daemon-reload")


def request(path, body=None, status=200, method=None, token=TOKEN, etag=None, key=None):
    headers = {"Content-Type": "application/json", "Authorization": "Bearer " + token}
    if etag:
        headers["If-Match"] = etag
    if key:
        headers["Idempotency-Key"] = key
    client = HTTPConnection("127.0.0.1", 18727, timeout=5)
    try:
        client.request(method or ("POST" if body is not None else "GET"), path,
                       None if body is None else json.dumps(body), headers)
        response = client.getresponse()
        data = json.loads(response.read())
        assert response.status in (status if isinstance(status, tuple) else (status,)), (
            path, response.status, (data.get("error") or {}).get("code"))
        if response.status >= 400:
            assert response.headers["X-Orion-Request-ID"] == data["error"]["request_id"]
        return data, response.headers
    finally:
        client.close()


def ready(n):
    wait(lambda: request("/health/ready", status=(200, 503))[0].get("spares") == n)


def finish(op, state):
    def done():
        operation = request(BASE + "/operations/" + op["id"])[0]
        value = operation["state"]
        assert value in ("pending", "running", "succeeded"), value
        assert operation.get("error") != "outcome_unknown", (op["kind"], "outcome_unknown")
        return value == "succeeded"
    wait(done)
    path = BOXES + "/" + op["resource_id"]
    assert request(path)[0]["status"]["phase"] == state
    return path


def create():
    key = secrets.token_hex(16)
    op = request(BOXES, SPEC, 202, key=key)[0]
    assert request(BOXES, SPEC, 202, key=key)[0]["id"] == op["id"]
    return finish(op, "ready")


def delete(path):
    tag = request(path)[1]["ETag"]
    op = request(path, status=202, method="DELETE", etag=tag, key=secrets.token_hex(16))[0]
    finish(op, "deleted")


def uid():
    raw = uuid.uuid4().hex
    return "req_" + str(uuid.UUID(raw[:12] + "7" + raw[13:]))


def execute(path, function, value="", status=200, ms=1000, size=256, rid=None):
    data = dict(exec_id=rid or uid(), function=function, input=value, timeout_ms=ms, max_bytes=size)
    return request(path + "/execs", data, status)[0]


def tests():
    ctl("start", API)
    wait(lambda: request("/health/live")[0]["mode"] == "flash")
    request("/health/ready", status=503)
    start = time.monotonic_ns()
    ctl("start", A)
    ready(1)
    print("ORION_COLD_SERVICE_NS", time.monotonic_ns() - start)
    # PTY alone is structurally invalid. A well-formed process+PTY request
    # reaches capability admission but must be rejected before scheduling.
    request(BOXES, dict(SPEC, required_capabilities=["pty"]), 400, key=secrets.token_hex(16))
    for caps in [["process"], ["filesystem"], ["raw_tcp"], ["durable_checkpoint"],
                 ["process", "pty"], ["network_proxy"], ["filesystem", "named_volume"], ["inbound_port"]]:
        request(BOXES, dict(SPEC, required_capabilities=caps), 422, key=secrets.token_hex(16))
    request(BOXES, dict(SPEC, image_or_template_ref="dev.v1"), 422, key=secrets.token_hex(16))
    request(BOXES, SPEC, 401, token="invalid")
    assert not request(BOXES)[0]["items"]
    a = create()
    request(a.replace(PROJECT, PROJECT[:-1]+"2") + "/execs", {}, 403)
    request(a + "/execs", {}, 401, token="invalid")
    request(a + "/execs", {"cmd": "unsupported"}, 400)
    request(a + ":hibernate", status=422, method="POST")
    execute(a, "process", status=400)
    execute(a, "echo", "x"*129, 400)
    assert execute(a, "echo", "hello Orion")["stdout"] == "hello Orion"
    assert execute(a, "read")["stdout"] == "0"
    rid = uid()
    assert execute(a, "increment", rid=rid)["stdout"] == "1"
    execute(a, "increment", status=409, rid=rid)
    assert execute(a, "increment")["stdout"] == "2"
    assert execute(a, "fixture")["stdout"] == "first\nsecond\n"
    out = execute(a, "fail")
    assert out["exit_code"] == 1 and out["stderr"] == "component failed\n"
    execute(a, "fixture", size=4, status=429)
    execute(a, "flood", status=429)
    print("PASS HTTP authentication, scope, capability admission, idempotency and stream caps")
    ctl("start", B)
    ready(1)
    b = create()
    assert execute(b, "read")["stdout"] == "0" and execute(a, "read")["stdout"] == "2"
    before = execute(a, "identity")["stdout"]
    request(a + ":rewind", dict(exec_id=uid()))
    assert execute(a, "read")["stdout"] == "0"
    after = execute(a, "identity")["stdout"]
    assert len({before, after, execute(b, "identity")["stdout"]}) == 3
    assert execute(b, "increment")["stdout"] == "1"
    print("PASS two isolated runners, retained state and explicit rewind")
    ctl("kill", "--signal=SIGKILL", A)
    ready(1)
    assert request(a)[0]["status"]["phase"] == "failed"
    execute(a, "read", status=503)
    assert execute(b, "increment")["stdout"] == "2"
    delete(a)
    delete(b)
    ready(2)
    print("PASS runner death, no lost identity reuse, sibling continuity and delete")
    for fixture, status in [("trap", 500), ("spin", 504)]:
        a = create()
        result = execute(a, fixture, status=status, ms=100)
        expected = "internal" if fixture == "trap" else "deadline_exceeded"
        assert result["error"]["code"] == expected
        print("PASS guest fixture", fixture, expected)
        assert request(a)[0]["status"]["phase"] == "failed"
        delete(a)
        ready(2)
    a = create()
    rid = uid()
    with ThreadPoolExecutor(1) as executor:
        job = executor.submit(execute, a, "spin", "", 409, 2500, 100, rid)
        def cancel():
            data = request(a + "/execs/" + rid + ":cancel", method="POST", status=(200, 404))[0]
            return data.get("cancel_requested")
        wait(cancel, 1.5)
        assert job.result()["error"]["code"] == "cancelled"
    delete(a)
    ready(2)
    print("PASS HTTP trap, infinite loop interruption, in-flight cancellation and fresh capacity")
    timings = []
    for _ in range(12):
        start = time.monotonic_ns()
        a = create()
        created = time.monotonic_ns()
        assert execute(a, "echo", "ok")["stdout"] == "ok"
        first = time.monotonic_ns()
        delete(a)
        deleted = time.monotonic_ns()
        ready(2)
        timings.append([created-start, first-start, deleted-first, time.monotonic_ns()-deleted])
    print("ORION_LOCAL_NS", json.dumps(timings))
    log = run("journalctl", "-u", API, "-o", "cat", "--no-pager")
    assert TOKEN not in log and "hello Orion" not in log
    samples = sorted(int(v.split()[-1]) for v in log.splitlines() if v.startswith("ORION_ACQUIRE_NS "))
    assert len(samples) == 17, samples
    print("ORION_ACQUIRE", json.dumps(dict(n=len(samples), ns=samples)))
    assert samples[len(samples)//2] < 5_000_000



BROKER = "orion-broker.service"
STATE = Path("/var/lib/orion-broker")
SCHEMA = b'{"name":"orion.byte_count","version":1,"input":{"text":"utf8[0..1024]"},"output":{"bytes":"u16[0..1024]"}}'
MODULE = "0061736d0100000001070160027f7f017f030201000707010372756e00000a09010700200020016a0b"


def checkpoint(box, token):
    """Inspect the real broker's committed origin while the sandbox is asleep."""
    assert not list(STATE.glob("*/state"))
    marker, = STATE.glob("*/checkpoint/ready")
    root = marker.parent
    origin, = root.glob("origin-*")
    for directory in (root.parent, root, origin):
        assert directory.is_dir() and not directory.is_symlink()
        assert directory.stat().st_mode & 0o777 == 0o700
    files = {p.name: p for p in origin.iterdir()}
    assert len(files) == 3
    paths = {"ready": marker}

    def read(path, limit):
        assert path.is_file() and not path.is_symlink()
        meta = path.stat()
        assert meta.st_uid == 60973 and meta.st_nlink == 1 and meta.st_mode & 0o077 == 0
        assert 0 < meta.st_size <= limit
        data = path.read_bytes()
        assert token.encode() not in data and TOKEN.encode() not in data
        return data

    def blob(descriptor, kind):
        path = files.pop(descriptor["digest"])
        assert descriptor["media_type"] == kind and descriptor["compression"] == "none"
        assert descriptor["encryption"] == ("none" if kind == "manifest" else "aes256_gcm")
        assert path.stat().st_mode & 0o777 == 0o400
        data = read(path, 48 * 1024**2 + 28 if kind == "memory" else 64 * 1024)
        assert len(data) == descriptor["size"]
        assert path.name == "sha256:" + hashlib.sha256(data).hexdigest()
        paths[kind] = path
        return data

    reference = json.loads(read(marker, 64 * 1024))
    envelope = json.loads(blob(reference["manifest"], "manifest"))
    assert reference["signature"] and envelope["signature"]
    manifest = envelope["manifest"]
    assert manifest["profile"]["snapshot_format_version"] == 1
    assert manifest["encryption"]["algorithm"] == "aes256_gcm"
    capture = manifest["capture"]
    assert capture["snapshot_id"] == reference["snapshot_id"]
    assert capture["scope"]["project"] == PROJECT
    assert capture["sandbox_id"] == box.rsplit("/", 1)[1]
    nonces = set()
    for kind in ("memory", "filesystem"):
        part, = manifest[kind + "_artifacts"]
        data = blob(part["descriptor"], kind)
        assert len(data) > (1024 if kind == "memory" else 28)
        assert part["nonce"] == data[:12].hex()
        nonces.add(part["nonce"])
    assert len(nonces) == 2 and not files
    return paths


def brokered():
    import socket
    ctl("stop", A, B, API)
    assert not STATE.exists()
    assert ctl("show", BROKER, "-p", "LoadState", "--value") == "not-found"
    run("useradd", "-M", "-u", "60973", "-g", "orion-flash",
        "-s", "/usr/sbin/nologin", "orion-flash-broker")
    run("install", "-m", "0555", "target/debug/orion-broker", CONFIG / "orion-broker")
    (ROOT / "broker").mkdir()
    for filename, owner in [("issuer", 60970), ("vault", 60973)]:
        path = CONFIG / filename
        path.touch(mode=0o400, exist_ok=False)
        path.write_bytes(secrets.token_bytes(32))
        os.chown(path, owner, 60970)
    digest = hashlib.sha256(SCHEMA).hexdigest()
    pins = sorted({s[4][0] for s in socket.getaddrinfo("example.com", 443, socket.AF_INET, socket.SOCK_STREAM)})
    policy = dict(version=1, revision=1, project=PROJECT, port=443, host="example.com",
                  addresses=pins, tool_digest=digest,
                  grants=["read", "write", "fetch", "tool", "secret", "checkpoint", "module"])
    (CONFIG / "policy").write_text(json.dumps(policy))
    (CONFIG / "revision").write_text("1")
    run(CONFIG / "orion-broker", "compile")
    for name in ("policy", "revision", "public", "bundle"):
        (CONFIG / name).chmod(0o444)
    env = CONFIG / "identity"
    env.write_text(env.read_text().replace("RUNTIME=flash\n", "RUNTIME=flash-brokered\n"))
    drop = SYSTEM / "orion-flash@.service.d"
    drop.mkdir()
    shutil.copyfile("deploy/systemd/orion-flash-brokered.conf", drop / "broker.conf")
    shutil.copyfile(Path("deploy/systemd") / BROKER, SYSTEM / BROKER)
    ctl("daemon-reload")
    ctl("start", BROKER, API)
    wait(lambda: Path("/run/orion-broker/broker.sock").is_socket())
    ctl("start", A, B)
    ready(2)
    assert ctl("show", BROKER, "-p", "LimitCORE", "--value") == "0"
    request(BOXES, SPEC, 422, key=secrets.token_hex(16))
    SPEC.update(image_or_template_ref="flash.v2",
                required_capabilities=["script", "filesystem", "network_proxy", "durable_checkpoint"])
    request(BOXES, dict(SPEC, required_capabilities=["raw_tcp"]), 422, key=secrets.token_hex(16))
    a = create()

    def call(op, data, status=200, arg=0, size=256, box=a, rid=None):
        body = dict(exec_id=rid or uid(), operation=op, input=data if isinstance(data, str) else json.dumps(data),
                    arg=arg, timeout_ms=2500, max_bytes=size)
        return request(box + "/calls", body, status)[0]

    def change(verb, phase, path=a):
        etag = request(path)[1]["ETag"]
        op = request(path + ":" + verb, status=202, method="POST", etag=etag, key=secrets.token_hex(16))[0]
        finish(op, phase)

    request(a + "/calls", {}, 401, token="wrong")
    request(a + "/calls", {"op": "host"}, 400)
    assert execute(a, "increment")["stdout"] == "1"
    before = execute(a, "identity")["stdout"]
    assert call("module", MODULE, arg=41)["stdout"] == "42"
    double = MODULE.replace("200020016a", "200041026c")
    assert call("module", double, arg=9)["stdout"] == "18"
    assert call("module", "00"*8)["exit_code"] == 1
    # A valid loop must exhaust fuel inside the guest without retiring the VM.
    loop = MODULE.split("0a09")[0] + "0a0b01090003400c000b41000b"
    assert call("module", loop)["exit_code"] == 1
    assert call("module", MODULE, arg=-3)["stdout"] == "-2"
    print("PASS user Wasm through authenticated API, fuel, validation and re-use")
    token = "isolated-fixture-" + secrets.token_hex(12)
    rid = uid()
    call("write", {"path": "note", "data": token}, rid=rid)
    call("write", {"path": "note", "data": "replay"}, 409, rid=rid)
    assert call("read", "note")["stdout"] == token
    call("read", "../note", 400)
    call("read", "note", 429, size=2)
    b = create()
    call("read", "note", 404, box=b)
    delete(b)
    ready(1)
    print("PASS mount confinement, replay refusal and cross-sandbox denial")
    assert json.loads(call("tool", dict(digest=digest, text="hello"))["stdout"]) == {"bytes": 5}
    call("tool", dict(digest="bad", text=token), 403)
    signer = dict(reference="dev/sign", message=token)
    signature = call("secret", signer)["stdout"]
    assert len(signature) == 64
    call("secret", "revoke")
    call("secret", signer, 403)
    print("PASS registered tool and revocable mediated signing")
    call("fetch", "https://169.254.169.254/", 403)
    call("fetch", "https://localhost/", 403)
    assert "Example Domain" in call("fetch", "https://example.com/", size=2048)["stdout"]
    print("PASS real TLS GET via pinned broker, denied metadata and loopback")
    change("hibernate", "hibernated")
    ready(2)
    ctl("stop", A, B, BROKER)
    sealed = checkpoint(a, token)
    print("PASS v1 manifest and encrypted memory and files with both runners and broker stopped",
          sealed["memory"].stat().st_size)
    ctl("start", BROKER)
    wait(lambda: Path("/run/orion-broker/broker.sock").is_socket())
    ctl("start", A, B)
    ready(2)
    change("resume", "ready")
    assert not sealed["ready"].parent.exists()
    assert execute(a, "read")["stdout"] == "1"
    after = execute(a, "identity")["stdout"]
    assert len(before) == len(after) == 32 and before[:16] != after[:16] and before[16:] != after[16:]
    assert call("module", MODULE, arg=41)["stdout"] == "42"
    assert call("read", "note")["stdout"] == token
    call("secret", signer, 403)
    print("PASS replacement processes, authenticated restore, state, reseed and files")
    change("hibernate", "hibernated")
    ready(2)
    delete(a)
    ready(2)
    assert not list(STATE.iterdir())
    for target in ("ready", "memory", "filesystem", "note"):
        damaged = create()
        call("write", {"path": "note", "data": token}, box=damaged)
        change("hibernate", "hibernated", damaged)
        ready(2)
        sealed = checkpoint(damaged, token)
        if target == "note":
            path = sealed["ready"].parent.parent / "files/note"
            assert not path.parent.is_symlink() and not path.is_symlink()
            assert path.stat().st_nlink == 1 and path.read_bytes() == token.encode()
        else:
            path = sealed[target]
        with path.open("r+b") as f:
            f.seek(-1, os.SEEK_END)
            byte = f.read(1)[0]
            f.seek(-1, os.SEEK_END)
            f.write(bytes([byte ^ 1]))
        etag = request(damaged)[1]["ETag"]
        op = request(damaged + ":resume", method="POST", status=202,
                     etag=etag, key=secrets.token_hex(16))[0]
        wait(lambda: request(BASE + "/operations/" + op["id"])[0]["state"] == "failed")
        assert request(damaged)[0]["status"]["phase"] == "failed"
        ready(2)
        delete(damaged)
        ready(2)
        assert not list(STATE.iterdir())
        print("PASS tampered", target, "rejected and failed lineage removed")
    for unit in (A, B, API, BROKER):
        log = run("journalctl", "-u", unit, "-o", "cat", "--no-pager")
        assert all(secret not in log for secret in (TOKEN, token, signature))
        assert ctl("show", unit, "-p", "LimitCORE", "--value") == "0"
    journal = run("journalctl", "-u", BROKER, "-o", "cat", "--no-pager")
    timings = [line for line in journal.splitlines() if line.startswith("ORION_CHECKPOINT_US ")]
    assert len([line for line in timings if line.endswith("ok=true")]) == 6
    assert len([line for line in timings if "resume_send=" in line]) == 1
    for line in timings:
        print(line)
    print("PASS sleeping deletion, journal redaction and disabled core dumps")


def signed_leases():
    """Use the same hardened units without admitting a new HTTP endpoint."""
    ctl("stop", A, B, API)
    run("install", "-m", "0555", "target/debug/examples/flash-lease", CONFIG / "flash-lease")
    drop = SYSTEM / (API + ".d")
    drop.mkdir()
    (drop / "lease.conf").write_text(
        "[Service]\nEnvironmentFile=\nExecStart=\n"
        f"ExecStart={CONFIG}/flash-lease {PROJECT}\n")
    ctl("daemon-reload")
    ctl("start", API)
    wait(lambda: Path("/run/orion-flash/control.sock").is_socket())
    ctl("start", A)

    def pid(unit):
        return int(ctl("show", unit, "-p", "MainPID", "--value"))

    def stopped(process):
        return any(line.startswith("State:") and line.split()[1] == "T"
                   for line in Path(f"/proc/{process}/status").read_text().splitlines())

    agent, first = pid(API), pid(A)
    assert agent > 1 and first > 1
    wait(lambda: stopped(agent), timeout=22)
    current = pid(A)
    assert current > 1 and current != first
    # No supervisor or controller can send a command or close a connection.
    # The isolated worker must expire on its own before we resume the agent.
    start = time.monotonic()
    wait(lambda: pid(A) not in (0, current), timeout=10)
    elapsed = time.monotonic() - start
    assert 3 < elapsed < 10 and stopped(agent) and pid(API) == agent
    ctl("kill", "--signal=SIGCONT", API)
    wait(lambda: stopped(agent) and "ORION_BROKER_PAUSE" in
         run("journalctl", "-u", API, "-o", "cat", "-n", "10", "--no-pager"))
    ctl("restart", BROKER)
    wait(lambda: Path("/run/orion-broker/broker.sock").is_socket())
    ctl("kill", "--signal=SIGCONT", API)
    wait(lambda: ctl("show", API, "-p", "ActiveState", "--value") == "inactive")
    assert ctl("show", API, "-p", "Result", "--value") == "success"
    log = run("journalctl", "-u", API, "-o", "cat", "--no-pager")
    assert TOKEN not in log and "ORION_LEASE_PAUSE" in log
    for evidence in ("PASS KVM signed renewal, retained guest, stale fences and signed stop",
                     "PASS KVM independent expiry, pidfd exit proof and fenced replacement",
                     "PASS KVM broker loss refused renewal and retired the exact worker"):
        assert evidence in log.splitlines()
        print(evidence)
    assert not list(STATE.iterdir())
    print("PASS managed sessions opened no broker workspaces")


if __name__ == "__main__":
    install()
    try:
        tests()
        brokered()
        signed_leases()
        runpy.run_path(str(Path(__file__).with_name("recovery.py")))["qualify"](sys.modules[__name__])
    except Exception:
        journal = run("journalctl", "-u", API, "-o", "cat", "--no-pager", check=False)
        print([v for v in journal.splitlines() if v.startswith("Flash rejected")][-3:])
        for unit in [A, B, API, BROKER]:
            logs = run("journalctl", "-u", unit, "-o", "cat", "-n", "10", "--no-pager", check=False)
            print(logs.replace(TOKEN, "[redacted]"))
        for line in run("journalctl", "-k", "-n", "100", "--no-pager", check=False).splitlines():
            if "orion-flash" in line and "apparmor" in line:
                print(line[:350])
        raise
    finally:
        ctl("stop", A, B, API, BROKER, check=False)
        for name in ("issuer","vault"):
            (CONFIG / name).unlink(missing_ok=True)
        (CONFIG / "identity").unlink(missing_ok=True)
    wait(lambda: all(not (Path("/sys/fs/cgroup/system.slice") / unit).exists() for unit in (A, B, API, BROKER, "orion-edge.service")))
    print("PASS Flash control and all worker cgroups removed")
