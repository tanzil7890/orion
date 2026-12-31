"""Real PostgreSQL and isolated KVM on the same disposable qualification VM."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import resource
import subprocess
import tempfile
import time

CONTROL = 60974
OWNER = 60975
GROUP = 60974
SOCKET = Path("/run/orion-managed/node.sock")


def child(uid, *args, env=None, data=None, expected=0, timeout=30):
    """No inherited groups, credentials, checkout access or database defaults."""
    out = subprocess.run(args, cwd="/", env={"PATH": os.defpath, "LC_ALL": "C", **(env or {})},
                         user=uid, group=GROUP, extra_groups=[], umask=0o077,
                         input=data, stdout=subprocess.PIPE, timeout=timeout)
    if out.returncode != expected:
        raise RuntimeError(f"{Path(args[0]).name} exited {out.returncode}, expected {expected}")
    return out.stdout


@contextmanager
def database():
    # PG16 is mandatory in the repository suite. This additional integration
    # test uses the hosted KVM image's installed server in a new private cluster.
    bindir = next((Path(f"/usr/lib/postgresql/{v}/bin") for v in (16, 17, 18)
                   if Path(f"/usr/lib/postgresql/{v}/bin/postgres").is_file()), None)
    if bindir is None:
        raise RuntimeError("PostgreSQL server missing on the KVM image")
    print(child(OWNER, bindir / "postgres", "--version").decode().strip())
    with tempfile.TemporaryDirectory(dir="/tmp", prefix="orion-pg-") as root:
        socket = Path(root)
        os.chown(socket, OWNER, GROUP)
        socket.chmod(0o750)
        data = socket / "data"
        child(OWNER, bindir / "initdb", "-D", data, "--no-locale", "--encoding=UTF8",
              "--auth-local=peer", "--auth-host=reject", timeout=60)
        args = [bindir / "pg_ctl", "-D", data, "-w", "-t", "15"]

        def start():
            child(OWNER, *args, "-l", socket / "server.log", "-o",
                  f"-h '' -k {socket} -c unix_socket_permissions=0770", "start")

        def stop():
            child(OWNER, *args, "-m", "fast", "stop")

        try:
            start()
            yield {"ORION_TEST_PG_SOCKET": root}, stop, start
        finally:
            if (data / "postmaster.pid").exists():
                stop()


def qualify(api):
    assert os.geteuid() == 0 and os.getenv("ORION_DISPOSABLE") == "github-hosted"
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    run, ctl, wait = api.run, api.ctl, api.wait
    ctl("stop", api.A, api.B, api.API)
    run("groupadd", "-g", str(GROUP), "orion_qualify")
    for uid, name in [(CONTROL, "orion_qualify"), (OWNER, "orion_pg")]:
        run("useradd", "-M", "-u", str(uid), "-g", "orion_qualify",
            "-s", "/usr/sbin/nologin", name)
    for name in ("flash-recovery-node", "flash-recovery-control"):
        run("install", "-m", "0555", "target/debug/examples/" + name, api.CONFIG / name)
    control = api.CONFIG / "flash-recovery-control"
    SOCKET.parent.mkdir()
    os.chown(SOCKET.parent, 60970, GROUP)
    SOCKET.parent.chmod(0o2750)
    assert not Path("/var/lib/orion-activation").exists()
    (api.SYSTEM / (api.API + ".d") / "lease.conf").write_text(
        "[Service]\nEnvironmentFile=\nExecStart=\n"
        f"ExecStart={api.CONFIG}/flash-recovery-node\n"
        "StateDirectory=orion-activation\nStateDirectoryMode=0700\n"
        "ReadWritePaths=/run/orion-managed\n")
    ctl("daemon-reload")

    def boot():
        SOCKET.unlink(missing_ok=True)
        ctl("restart", api.BROKER)
        wait(lambda: Path("/run/orion-broker/broker.sock").is_socket())
        ctl("start", api.API)
        wait(lambda: Path("/run/orion-flash/control.sock").is_socket())
        ctl("start", api.A)
        wait(lambda: SOCKET.is_socket() and SOCKET.stat().st_mode & 0o777 == 0o660)
        assert SOCKET.stat().st_gid == GROUP

    def halt():
        ctl("stop", api.A, api.API)

    agent, controller = api.CONFIG / "agent.json", api.CONFIG / "controller.json"
    try:
        with database() as (env, stop_db, start_db):
            configs = json.loads(child(OWNER, control, "provision", api.PROJECT,
                                       env=dict(env, ORION_TEST_PG_USER="orion_pg")))
            for path, uid, config in [(agent, 60970, configs[0]), (controller, CONTROL, configs[1])]:
                path.touch(mode=0o400, exist_ok=False)
                path.write_text(json.dumps(config))
                os.chown(path, uid, GROUP)

            def stage(name, expected=0, data=None):
                print("KVM recovery stage", name)
                result = child(CONTROL, control, name, env=env, expected=expected,
                               data=json.dumps(data).encode())
                return json.loads(result) if result else None

            boot()
            first = stage("start", 42)
            stop_db()
            stage("offline", data=first)
            print("PASS lease-bound guest calls continued without the database")
            start_db()
            time.sleep(3.2)  # No ticket replay after unacknowledged delivery.
            checkpoint = stage("hibernate", 42, [first, first])
            print("PASS PostgreSQL rediscovered the live KVM writer and retained its counter")
            halt()
            root, = api.STATE.glob("managed-*")
            register, = (api.STATE / ".managed").glob("*/authority")
            assert root.name == "managed-" + register.parent.name and not (root / "files").exists()
            ready = root / "checkpoint" / "ready"
            assert hashlib.sha256(ready.read_bytes()).digest() == bytes(checkpoint)
            authority = register.read_bytes()
            stop_db()
            start_db()
            boot()
            time.sleep(3.2)
            second = stage("resume", 42, checkpoint)
            assert not ready.exists() and register.read_bytes() != authority
            print("PASS durable handoff survived PostgreSQL, broker, node and controller restarts")
            time.sleep(3.2)
            stage("stop", 42, [first, second])
            assert not root.exists() and register.is_file()
            print("PASS KVM resume restored state, reseeded both identities and fenced the old grant")
            halt()
            boot()
            time.sleep(3.2)
            stage("delete")
            print("PASS confirmed exit, broker cleanup, retained tombstone and explicit deletion")

            # Crash the agent while a second VM holds an unacknowledged lease.
            # The restarted agent has the journal but no pidfd for that worker.
            stage("start", 42)
            ctl("kill", "--signal=SIGKILL", api.API)
            wait(lambda: ctl("show", api.API, "-p", "ActiveState", "--value") == "failed")
            halt()
            boot()
            time.sleep(3.2)
            stage("unknown")
            time.sleep(17)  # 15 second maximum grant plus 5 second reclaim margin.
            stage("reap")
            print("PASS agent loss refused readiness and retained disk after compute expiry")
    finally:
        ctl("stop", api.A, api.API, api.BROKER, check=False)
        agent.unlink(missing_ok=True)
        controller.unlink(missing_ok=True)
