"""Real PostgreSQL and isolated KVM on the same disposable qualification VM."""
from contextlib import contextmanager
import hashlib
import json
import os
from pathlib import Path
import resource
import runpy
import secrets
import shutil
import subprocess
import tempfile
import time

CONTROL = 60974
OWNER = 60975
GROUP = 60974
EDGE = 60976
CLIENT = 60977
SERVICE = "orion-edge.service"
EXEC = Path("/run/orion-edge/exec.sock")
ADMIN = Path("/run/orion-edge-admin/control.sock")
ROUTE = Path("/run/orion-route/node.sock")
SOCKET = Path("/run/orion-managed/node.sock")


def child(uid, *args, env=None, data=None, expected=0, timeout=30):
    """No inherited groups, credentials, checkout access or database defaults."""
    out = subprocess.run(args, cwd="/", env={"PATH": os.defpath, "LC_ALL": "C", **(env or {})},
                         user=uid, group=CLIENT if uid == CLIENT else GROUP, extra_groups=[], umask=0o077,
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
    assert ctl("show", SERVICE, "-p", "LoadState", "--value") == "not-found"
    for uid, name in [(EDGE, "orion-edge"), (CLIENT, "orion-client")]:
        run("groupadd", "-g", str(uid), name)
        run("useradd", "-M", "-u", str(uid), "-g", name, "-s", "/usr/sbin/nologin", name)
    run("install", "-m", "0555", "target/debug/orion-edge", api.CONFIG / "orion-edge")
    for script in ("sdk/python/orion_edge.py", "tests/integration/edge-node/preview_live.py"):
        run("install", "-m", "0444", script, api.CONFIG / Path(script).name)
    shutil.copyfile(Path("deploy/systemd") / SERVICE, api.SYSTEM / SERVICE)
    for name in ("flash-recovery-node", "flash-recovery-control"):
        run("install", "-m", "0555", "target/debug/examples/" + name, api.CONFIG / name)
    control = api.CONFIG / "flash-recovery-control"
    for endpoint, uid, gid in [(SOCKET, 60970, GROUP), (ROUTE, 60970, EDGE),
                               (ADMIN, EDGE, GROUP), (EXEC, EDGE, CLIENT)]:
        endpoint.parent.mkdir()
        os.chown(endpoint.parent, uid, gid)
        endpoint.parent.chmod(0o2750)
    hosts = runpy.run_path("tests/integration/edge-node/private_hosts.py")
    assert not Path("/var/lib/orion-activation").exists()
    assert not Path("/var/lib/orion-replay").exists()
    (api.SYSTEM / (api.API + ".d") / "lease.conf").write_text(
        "[Service]\nEnvironmentFile=\nExecStart=\n"
        f"ExecStart={api.CONFIG}/flash-recovery-node\n"
        "NetworkNamespacePath=/run/netns/orion-private-node\n"
        "IPAddressAllow=10.77.0.2/32\nEnvironment=ORION_QUALIFY_ROUTE_LISTEN=10.77.0.1:9443\n"
        "StateDirectory=orion-activation orion-replay\nStateDirectoryMode=0700\n"
        "ReadWritePaths=/run/orion-managed /run/orion-route\n")
    ctl("daemon-reload")

    def start_edge():
        for path in (EXEC, ADMIN):
            path.unlink(missing_ok=True)
        ctl("start", SERVICE)
        for path, gid in [(EXEC, CLIENT), (ADMIN, GROUP), (ROUTE, EDGE)]:
            wait(lambda: path.is_socket() and path.stat().st_mode & 0o777 == 0o660)
            assert path.stat().st_gid == gid

    def client(action, token, data=None):
        # Never put a bearer credential or cursor on the command line.
        return json.loads(child(CLIENT, "/usr/bin/python3", "-I", "-u",
                                api.CONFIG / "preview_live.py", action,
                                data=json.dumps([token, data]).encode()))

    def boot():
        ROUTE.unlink(missing_ok=True)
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

    initialize = api.CONFIG / "replay.initialize"
    replay_key = api.CONFIG / "replay.key"
    public = api.CONFIG / "edge.json"
    agent, controller = api.CONFIG / "agent.json", api.CONFIG / "controller.json"
    try:
        with hosts["network"](api), database() as (env, stop_db, start_db):
            initialize.touch(mode=0o400, exist_ok=False)
            replay_key.touch(mode=0o400, exist_ok=False)
            replay_key.write_bytes(secrets.token_bytes(32))
            os.chown(replay_key, 60970, 60970)
            configs = json.loads(child(OWNER, control, "provision", api.PROJECT,
                                       env=dict(env, ORION_TEST_PG_USER="orion_pg")))
            public.touch(mode=0o444, exist_ok=False)
            public.write_text(json.dumps(configs[2]))
            public.chmod(0o444)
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
            initialize.unlink()
            first = stage("start", 42)
            stop_db()
            stage("offline", data=first)
            print("PASS lease-bound guest calls continued without the database")
            start_db()
            time.sleep(3.2)  # No ticket replay after unacknowledged delivery.
            start_edge()
            token = stage("grant", data=first)
            stop_db()  # Controller has exited. No outstanding DB sessions.
            pending = client("begin", token, first[1])
            hot = stage("drain")
            assert hot["edge"]["misses"] == 0 and hot["edge"]["reuses"] >= 1
            assert sum(hot["edge"]["auth"]) >= 7 and sum(hot["node"]["dispatch"]) >= 4
            assert client("drained", token)
            ctl("stop", SERVICE)
            image = Path("/var/lib/orion-replay/replay.v1")
            sealed = image.read_bytes()
            assert image.stat().st_mode & 0o777 == 0o600
            assert all(v.encode() not in sealed for v in (first[1], token, pending[0]["resume_token"]))
            stage("reload")
            start_edge()
            assert client("finish", token, pending)
            cold = stage("stats")
            assert cold["edge"]["misses"] == 1 and cold["edge"]["connections"] == 1
            assert cold["edge"]["reuses"] >= 2 and sum(cold["node"]["dispatch"]) >= 6
            assert sum(cold["edge"]["dispatch"]) == 3
            assert sum(cold["node"]["dispatch"]) == sum(hot["node"]["dispatch"]) + 2
            print("PASS encrypted replay recovered after the node discarded its stream table")
            print("ORION_EDGE_METRICS", json.dumps({"pushed": hot, "replacement": cold}))
            print("PASS private edge streamed KVM output without PostgreSQL or the controller")
            print("PASS drain, one cold lookup, ordered reconnect and unchanged VM identity")
            start_db()
            checkpoint = stage("hibernate", 42, [first, first])
            assert client("revoked", token)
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
            # Warm an independent OS before issuing the short-lived credential.
            with hosts["boot"](api.CONFIG) as peer:
                boot()
                time.sleep(3.2)
                second = stage("resume", 42, checkpoint)
                assert not ready.exists() and register.read_bytes() != authority
                print("PASS durable handoff survived PostgreSQL, broker, node and controller restarts")
                time.sleep(3.2)
                token = stage("grant", data=second)
                assert client("fresh", token, second[1])
                stop_db()
                pending = client("begin", token, second[1])
                before = stage("stats")["node"]
                stage("reload")
                # RTC initialization on the second kernel has whole-second
                # resolution. Spend part of the grant, never extend its expiry.
                time.sleep(1.1)
                hosts["resume"](peer, token, pending)
                after = stage("stats")["node"]
                assert sum(after["total"]) == sum(before["total"]) + 3
                assert sum(after["dispatch"]) == sum(before["dispatch"]) + 2
                print("PASS private cross-kernel mTLS replay and two KVM reads without PostgreSQL")
                start_db()
            stage("stop", 42, [first, second])
            assert client("revoked", token)
            print("PASS revoked edge grants refused on hibernate and stop across generation change")
            ctl("stop", SERVICE)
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
    except Exception:
        print(run("journalctl", "-u", SERVICE, "-o", "cat", "-n", "10", "--no-pager", check=False))
        raise
    finally:
        ctl("stop", SERVICE, api.A, api.API, api.BROKER, check=False)
        replay_key.unlink(missing_ok=True)
        initialize.unlink(missing_ok=True)
        public.unlink(missing_ok=True)
        agent.unlink(missing_ok=True)
        controller.unlink(missing_ok=True)
