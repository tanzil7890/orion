"""Run the store integration tests against a disposable PostgreSQL 16 cluster."""
from contextlib import contextmanager
import os
from pathlib import Path
import pwd
import signal
import subprocess as sp
import sys
import tempfile
import time

ROOT = Path(__file__).resolve().parents[1]
CARGO = ["cargo", "test", "--locked", "-p", "orion-store", "--test", "postgres",
         "--", "--ignored", "--test-threads=1"]
RECONCILE = ["cargo", "test", "--locked", "-p", "orion-control", "--features", "dev-reconcile",
             "--test", "reconcile", "--", "--ignored", "--test-threads=1"]


def binaries():
    default = ("/opt/homebrew/opt/postgresql@16/bin" if sys.platform == "darwin"
               else "/usr/lib/postgresql/16/bin")
    directory = Path(os.environ.get("ORION_PG_BINDIR", default))
    for tool in ("initdb", "pg_isready", "postgres"):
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
        # Own a foreground postmaster so startup failures and cancellation use
        # the same cleanup path. Never start, probe or stop a system cluster.
        server = sp.Popen([bindir / "postgres", "-D", data, "-h", "", "-k", socket,
                           "-p", "5432", "-c", "unix_socket_permissions=0700",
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
            yield dict(env, ORION_TEST_PG_SOCKET=socket, ORION_TEST_PG_USER=user)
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


def main():
    signal.signal(signal.SIGTERM, terminate)
    with cluster() as env:
        result = sp.run(CARGO, cwd=ROOT, env=env)
        return result.returncode or sp.run(RECONCILE, cwd=ROOT, env=env).returncode


if __name__ == "__main__":
    sys.exit(main())
