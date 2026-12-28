"""Destructive fault tests are confined to the fixed units on a fresh CI VM."""
import json
import os
import signal
import select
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
    directory = SYSTEM / (SLOTS[0] + ".d")
    directory.mkdir()
    (directory / "test.conf").write_text("[Service]\nEnvironmentFile=/run/orion-test/fault\n")
    ctl("daemon-reload")


def inactive():
    return all(prop(unit, "ActiveState") in ("inactive", "failed") for unit in UNITS)


def clean():
    return not Path("/run/orion-node").exists() and all(
        not (CGROUP / unit).exists() for unit in UNITS)


def start(fault=""):
    require(clean(), "dirty host before start")
    failed = [u for u in UNITS if prop(u, "ActiveState") == "failed"]
    if failed:
        ctl("reset-failed", *failed)
    (ROOT / "fault").write_text(f"ORION_FAULT={fault}\n")
    ctl("start", NODE)


def finish():
    wait(inactive, "node shutdown")
    wait(clean, "leaked runtime or cgroup", 4)


def events(unit):
    return run("journalctl", "-u", unit, "-o", "cat", "-n", "15", "--no-pager")


def barrier(name):
    unit = SLOTS[0]
    invocation = prop(unit, "InvocationID")
    require(len(invocation) == 32, "missing runner invocation")
    wait(lambda: "qualification barrier " + name in run(
        "journalctl", "_SYSTEMD_INVOCATION_ID=" + invocation, "-o", "cat",
        "--no-pager", check=False), f"expected {name} barrier", 8)


def success():
    finish()
    for unit in UNITS:
        require(prop(unit, "Result") == "success", f"failed unit {unit}")
    require(not JOURNAL.exists(), "leaked journal")


def cycle():
    start()
    success()


def ns(pid):
    return {name: os.readlink(f"/proc/{pid}/ns/{name}")
            for name in ("pid", "net", "mnt", "ipc")}


def watch(pids):
    owned = [ns(pid) for pid in pids]
    for space in owned:
        require(all(space[k] != v for k, v in ns(1).items()), "host namespace shared")
    fds = [os.pidfd_open(pid) for pid in pids]

    def released():
        for fd in fds:
            require(select.select([fd], [], [], 0)[0], "process survived")
            os.close(fd)
        visible = set(run("lsns", "-n", "-o", "NS").split())
        for space in owned:
            require(all(s.split("[")[1][:-1] not in visible for s in space.values()),
                    "namespace or mount survived")
        require(not any("orion-test/root" in line for line in
                        Path("/proc/1/mountinfo").read_text().splitlines()), "host mount leak")

    return released


def read_values(file):
    return {k: int(v) for line in (CGROUP / SLOTS[0] / file).read_text().splitlines()
            for k, v in [line.split()]}


def resource_limits():
    start("resources")
    barrier("resources")
    group = CGROUP / SLOTS[0]
    actual = {key: (group / key).read_text().strip() for key in
              ["cpu.max", "memory.max", "pids.max", "io.max"]}
    require(actual["cpu.max"] == f"{CONFIG['cpu_millis'] * 100} 100000", "CPU quota")
    require(int(actual["memory.max"]) == CONFIG["memory_mib"] * 1024**2, "memory quota")
    require(int(actual["pids.max"]) == CONFIG["tasks"], "task quota")
    require(all(f"{d}bps={CONFIG['bytes_per_second']}" in actual["io.max"].split()
                for d in ("r", "w")), "I/O quota")
    print("Enforced cgroup profile", actual)
    require(read_values("cpu.stat")["nr_throttled"] > 0, "no CPU throttling")
    require(read_values("pids.events")["max"] > 0, "no task throttling")
    pids = [int(prop(unit, "MainPID")) for unit in SLOTS]
    released = watch(pids)
    require(all(ns(pids[0])[k] != ns(pids[1])[k] for k in ns(pids[0])),
            "slots share namespaces")
    success()
    released()
    print("PASS distinct namespaces, CPU throttling, pids, FD exhaustion and full scratch disk")
    start("memory")
    wait(lambda: prop(SLOTS[0], "Result") == "oom-kill", "memory cap not enforced", 6)
    ctl("stop", *UNITS)
    finish()
    print("PASS memory enforcement and failed slot cleanup")


def crash(fault, action):
    start(fault)
    barrier(fault)
    record = json.loads(JOURNAL.read_text())
    pid = record["process"]["pid"]
    require(record["version"] == 2 and record["slot"] == "A", "wrong ownership")
    group = CGROUP / SLOTS[0]
    members = list(map(int, (group / "cgroup.procs").read_text().split()))
    require(pid in members, "wrong activation owner")
    if fault == "exec":
        require(len(members) >= 2, "missing descendant")
    released = watch(members)
    if action == "kill-node":
        ctl("kill", "--signal=KILL", NODE)
    elif action == "kill-runner":
        ctl("kill", "--signal=KILL", SLOTS[0])
    elif action == "stop":
        ctl("stop", NODE)
    elif action == "expiry":
        node = os.pidfd_open(int(prop(NODE, "MainPID")))
        try:
            signal.pidfd_send_signal(node, signal.SIGSTOP)
            wait(lambda: not group.exists(), "watchdog failed", 4)
            require(prop(SLOTS[0], "ExecMainStatus") == "124", "wrong hard stop")
        finally:
            signal.pidfd_send_signal(node, signal.SIGCONT)
            os.close(node)
    else:
        raise ValueError(action)
    finish()
    released()
    require(JOURNAL.exists(), "ownership lost during failure")
    cycle()
    print(f"PASS {action} during {fault}, process and namespace cleanup, restart recovery")


def malformed():
    start("bad-reply")
    finish()
    require(prop(NODE, "Result") == "success" and prop(SLOTS[0], "Result") != "success",
            "hostile runner not quarantined")
    log = events(NODE)
    require("quarantined malformed runner A" in log and "isolated slot B completed" in log,
            "healthy slot unavailable")
    require(not JOURNAL.exists(), "bad reply leaked ownership")
    print("PASS oversized runner reply quarantined, healthy slot served")


def wrong_profile():
    dropin = SYSTEM / (SLOTS[0] + ".d") / "mismatch.conf"
    dropin.write_text("[Service]\nCPUQuota=5%\n")
    ctl("daemon-reload")
    try:
        start()
        finish()
        require(prop(NODE, "Result") != "success" and "refused: cpu.max" in events(NODE),
                "node admitted a different resource profile")
        require(not JOURNAL.exists(), "dispatched before validating cgroup")
        print("PASS mismatched service profile refused before activation")
    finally:
        dropin.unlink()
        ctl("daemon-reload")


def main():
    install()
    try:
        for _ in range(10):
            cycle()
        log = run("journalctl", "-u", NODE, "-o", "cat", "--no-pager")
        for slot in ("A","B"):
            require(log.count(f"isolated slot {slot} completed [0,1,2], fenced and released") == 10,
                    "expected 10 confirmations per slot")
        print("PASS 20 isolated activations with zero residual cgroups, sockets or records")
        resource_limits()
        wrong_profile()
        malformed()
        crash("activation", "kill-runner")
        crash("activation", "kill-node")
        crash("exec", "stop")
        crash("exec", "expiry")
        cycle()
        print("PASS post-failure activation")
    finally:
        ctl("stop", *UNITS, check=False)
        for unit in UNITS:
            print(run("journalctl", "-u", unit, "-o", "cat", "-n", "15", "--no-pager", check=False))
        print(run("journalctl", "-k", "-g", "orion-fixture", "-n", "8", "--no-pager", check=False))


if __name__ == "__main__":
    main()
