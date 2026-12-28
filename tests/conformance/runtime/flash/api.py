"""Real loopback HTTP -> node -> disposable KVM service on a clean hosted VM."""
from concurrent.futures import ThreadPoolExecutor
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import secrets
import shutil
import subprocess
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
        value = request(BASE + "/operations/" + op["id"])[0]["state"]
        assert value in ("pending", "running", "succeeded"), value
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


if __name__ == "__main__":
    install()
    try:
        tests()
    except Exception:
        journal = run("journalctl", "-u", API, "-o", "cat", "--no-pager", check=False)
        print([v for v in journal.splitlines() if v.startswith("Flash rejected")][-3:])
        for unit in [A, B, API]:
            logs = run("journalctl", "-u", unit, "-o", "cat", "-n", "10", "--no-pager", check=False)
            print(logs.replace(TOKEN, "[redacted]"))
        for line in run("journalctl", "-k", "-n", "100", "--no-pager", check=False).splitlines():
            if "orion-flash" in line and "apparmor" in line:
                print(line[:350])
        raise
    finally:
        ctl("stop", A, B, API, check=False)
        (CONFIG / "identity").unlink(missing_ok=True)
    wait(lambda: all(not (Path("/sys/fs/cgroup/system.slice") / unit).exists() for unit in (A, B, API)))
    print("PASS Flash control and all worker cgroups removed")
