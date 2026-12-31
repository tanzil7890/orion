"""Run the store integration tests against a disposable PostgreSQL 16 cluster."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import pwd
import re
import secrets
import signal
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CARGO = ["cargo", "test", "--locked", "-p", "orion-store", "--features", "dev-model", "--test", "postgres",
         "--", "--ignored", "--test-threads=1"]
RECONCILE = ["cargo", "test", "--locked", "-p", "orion-control", "--features", "dev-reconcile",
             "--test", "reconcile", "--", "--ignored", "--test-threads=1"]

HTTP = ["cargo", "test", "--locked", "-p", "orion-control", "--features", "dev-postgres",
        "--test", "postgres_http", "--", "--ignored", "--test-threads=1"]


def binaries():
    default = ("/opt/homebrew/opt/postgresql@16/bin" if sys.platform == "darwin"
               else "/usr/lib/postgresql/16/bin")
    directory = Path(os.environ.get("ORION_PG_BINDIR", default))
    for tool in ("initdb", "pg_isready", "postgres", "psql"):
        path = directory / tool
        if not path.is_absolute() or not path.is_file() or not os.access(path, os.X_OK):
            raise SystemExit(f"Missing {path}. Set ORION_PG_BINDIR to an absolute PostgreSQL 16 bin directory")
        version = sp.check_output([path, "--version"], text=True, timeout=5).strip()
        if "(PostgreSQL) 16." not in version:
            raise SystemExit(f"Expected PostgreSQL 16 at {path}, found {version}")
    print(version, directory, flush=True)
    return directory


@contextmanager
def cluster():
    if os.geteuid() == 0:
        raise SystemExit("Run PostgreSQL tests as an unprivileged user")
    user = pwd.getpwuid(os.geteuid()).pw_name
    bindir = binaries()
    env = {k: v for k, v in os.environ.items() if not k.startswith("PG") and k != "DATABASE_URL"}
    pg_env = {"PATH": str(bindir) + os.pathsep + os.defpath, "LC_ALL": "C"}
    # Short absolute names fit macOS Unix sockets. The directory is mode 0700.
    with tempfile.TemporaryDirectory(prefix="orion-pg-", dir="/tmp") as socket:
        data = Path(socket) / "data"
        sp.run([bindir / "initdb", "-D", data, "-U", user, "--no-locale", "--encoding=UTF8",
                "--auth-local=peer", "--auth-host=reject"], check=True, env=pg_env,
               stdout=sp.DEVNULL, timeout=60)
        # Allow this OS identity to connect as the restricted test login.
        # Peer authentication remains mandatory, including for the owner.
        if not re.fullmatch(r"[a-zA-Z0-9_.-]+", user) or user == "orion_http":
            raise SystemExit("Unsupported test owner")
        hba, ident = Path(socket) / "hba.conf", Path(socket) / "ident.conf"
        hba.write_text("local all orion_http peer map=orion_test\n"
                       "local all all peer\nhost all all all reject\n")
        ident.write_text(f'orion_test "{user}" orion_http\n')
        # Own a foreground postmaster so startup failures and cancellation use
        # the same cleanup path. Never start, probe or stop a system cluster.
        server = sp.Popen([bindir / "postgres", "-D", data, "-h", "", "-k", socket,
                           "-p", "5432", "-c", "unix_socket_permissions=0700",
                           "-c", f"hba_file={hba}", "-c", f"ident_file={ident}",
                           "-c", "log_min_messages=fatal", "-c", "log_min_error_statement=panic"],
                          env=pg_env, start_new_session=True)
        try:
            deadline = time.monotonic() + 30
            while server.poll() is None and time.monotonic() < deadline:
                status = sp.run([bindir / "pg_isready", "-q", "-t", "1", "-h", socket,
                                 "-p", "5432", "-U", user, "-d", "postgres"], env=pg_env, timeout=3)
                if status.returncode == 0:
                    break
                time.sleep(0.1)
            else:
                raise SystemExit("Private PostgreSQL server did not become ready")
            yield dict(env, ORION_TEST_PG_SOCKET=socket, ORION_TEST_PG_USER=user,
                       ORION_TEST_PSQL=str(bindir / "psql"))
            if server.poll() is not None:
                raise SystemExit("Private PostgreSQL server exited during tests")
        finally:
            if server.poll() is None:
                server.send_signal(signal.SIGINT)  # PostgreSQL fast shutdown.
                try:
                    server.wait(timeout=30)
                except sp.TimeoutExpired:
                    server.kill()
                    server.wait()
                    raise


def terminate(signum, _frame):
    raise SystemExit(128 + signum)


def serve(env):
    project = json.loads(sp.check_output(["target/debug/examples/postgres-demo"],
                                         cwd=ROOT, env=env, timeout=30))
    print("Temporary PostgreSQL lifecycle model. No guest execution. "
          "Stopping removes this demo database.", flush=True)
    print("Project", project["project"], flush=True)
    if "ORION__CONTROL__TOKEN" not in env:
        env["ORION__CONTROL__TOKEN"] = secrets.token_hex(32)
        print("Generated a private token. Set ORION__CONTROL__TOKEN before startup for client access.",
              flush=True)
    env.update(ORION__ENVIRONMENT="development", ORION__CONTROL__RUNTIME="postgres-model",
               ORION__CONTROL__DB_SOCKET=env["ORION_TEST_PG_SOCKET"],
               ORION__CONTROL__DB_USER="orion_http", ORION__CONTROL__DB_NAME=project["database"],
               ORION__CONTROL__ORG_ID=project["org"], ORION__CONTROL__PROJECT_ID=project["project"])
    child = sp.Popen(["target/debug/orion-control", "serve"], cwd=ROOT,
                     env={k: v for k, v in env.items() if not k.startswith("ORION_TEST_")})
    try:
        return child.wait()
    except KeyboardInterrupt:
        return 0
    finally:
        if child.poll() is None:
            child.terminate()
            try:
                child.wait(timeout=7)
            except sp.TimeoutExpired:
                child.kill()
                child.wait()


def main(demo=False):
    signal.signal(signal.SIGTERM, terminate)
    with cluster() as env:
        if demo:
            return serve(env)
        for suite in (CARGO, RECONCILE, HTTP):
            result = sp.run(suite, cwd=ROOT, env=env)
            if result.returncode:
                return result.returncode
        return 0


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["serve"]):
        raise SystemExit("usage: postgres.py [serve]")
    sys.exit(main(demo=bool(sys.argv[1:])))
