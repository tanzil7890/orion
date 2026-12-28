"""Destructive fault tests are confined to the fixed units on a fresh CI VM."""
import os
from pathlib import Path
import shutil
import subprocess
import time
import tomllib

ROOT = Path("/run/orion-test")
SYSTEM = Path("/run/systemd/system")
CONFIG = tomllib.loads(Path("deploy/local/node-config.toml").read_text())
NODE = "orion-node.service"
SLOTS = ["orion-runner@a.service", "orion-runner@b.service"]
UNITS = [NODE, *SLOTS]
JOURNAL = Path("/var/lib/orion-node/.orion/orion-activation-v1.json")
CGROUP = Path("/sys/fs/cgroup/system.slice")


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def run(*command, check=True):
    return subprocess.run(command, check=check, text=True, timeout=20,
                          stdout=subprocess.PIPE).stdout.strip()


def ctl(*args, **kwargs):
    return run("systemctl", *args, **kwargs)


def prop(unit, name):
    return ctl("show", unit, "-p", name, "--value")


def wait(predicate, why, seconds=16):
    until = time.monotonic() + seconds
    while not predicate():
        if time.monotonic() > until:
            raise TimeoutError(why)
        time.sleep(0.025)


def install():
    require(os.geteuid() == 0 and os.environ.get("ORION_DISPOSABLE") == "github-hosted",
            "requires the disposable GitHub job")
    for path in [ROOT, Path("/etc/orion"), Path("/var/lib/orion-node"),
                 Path("/run/orion-node"), SYSTEM / NODE, SYSTEM / "orion-runner@.service"]:
        require(not path.exists(), f"existing installation {path}")
    for unit in UNITS:
        require(prop(unit, "LoadState") == "not-found", f"existing unit {unit}")
    ROOT.mkdir()
    run("groupadd", "-g", str(CONFIG["socket_gid"]), "orion-control")
    for name, key in [("node", "node_uid"), ("a", "runner_a_uid"), ("b", "runner_b_uid")]:
        run("useradd", "-M", "-u", str(CONFIG[key]), "-g", "orion-control",
            "-s", "/usr/sbin/nologin", "orion-" + name)
    etc = Path("/etc/orion")
    etc.mkdir()
    # World-readable canaries distinguish isolation from ordinary file permissions.
    (etc / "credentials").write_text("fixture only")
    shutil.copyfile("deploy/local/node-config.toml", etc / "node-config.toml")
    root = ROOT / "root"
    for directory in ["dev", "proc", "sys", "tmp", "run", "etc", "control", "usr", "var"]:
        (root / directory).mkdir(parents=True)
    (root / "policy-canary").write_text("must be denied by the LSM")
    (root / "policy-canary").chmod(0o644)
    runner = Path("target/debug/orion-runner")
    shutil.copy2("target/debug/orion-node", ROOT / "orion-node")
    shutil.copy2(runner, root / "orion-runner")
    for token in run("ldd", runner).split():
        if token.startswith("/"):
            require(token.startswith(("/lib/", "/lib64/", "/usr/lib/")), "unexpected library")
            dest = root / token.lstrip("/")
            dest.parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(token, dest)
            dest.chmod(0o755)
    for unit in [NODE, "orion-runner@.service"]:
        shutil.copyfile(Path("deploy/systemd") / unit, SYSTEM / unit)
    run("apparmor_parser", "-a", "deploy/systemd/orion-fixture.apparmor")
    require("orion-fixture (enforce)" in Path("/sys/kernel/security/apparmor/profiles").read_text().splitlines(),
            "AppArmor enforcement required")
    ctl("daemon-reload")


def inactive():
    return all(prop(unit, "ActiveState") in ("inactive", "failed") for unit in UNITS)


def clean():
    return not Path("/run/orion-node").exists() and all(
        not (CGROUP / unit).exists() for unit in UNITS)


def cycle():
    ctl("start", NODE)
    wait(inactive, "node shutdown")
    for unit in UNITS:
        require(prop(unit, "Result") == "success", f"failed unit {unit}")
    wait(clean, "leaked runtime or cgroup", 4)
    require(not JOURNAL.exists(), "leaked journal")
    print("Two isolated one-use lifetimes passed, empty journal and cgroups", flush=True)


def main():
    install()
    try:
        cycle()
    finally:
        ctl("stop", *UNITS, check=False)
        for unit in UNITS:
            print(run("journalctl", "-u", unit, "-o", "cat", "-n", "15", "--no-pager", check=False))
        print(run("journalctl", "-k", "-g", "orion-fixture", "-n", "8", "--no-pager", check=False))


if __name__ == "__main__":
    main()
