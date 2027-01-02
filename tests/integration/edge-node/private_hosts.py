"""Two isolated Linux kernels on a disposable KVM runner. No external interface."""
from contextlib import contextmanager
import json
import os
from pathlib import Path
import re
import runpy
import select
import shutil
import subprocess
import tempfile
import time
import uuid

HERE = Path(__file__).resolve().parent
NS = "orion-private-node"
VMM = 60978
NODE = 60970
LINK = ["ip", "netns", "exec", NS]


def install(source, dest, mode):
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(source, dest)
    dest.chmod(mode)


def image(work, config):
    # No root disk, package manager, host mounts, external DNS or cloud keys.
    # Only disposable edge TLS identities are included in this image.
    root = work / "image"
    for folder in ("bin", "dev", "proc", "sys", "modules", "run"):
        (root / folder).mkdir(parents=True)
    (root / "orion-test-image").touch()
    install(HERE / "edge-init.sh", root / "init", 0o555)
    install("/bin/busybox", root / "bin/busybox", 0o555)
    install("/usr/bin/setpriv", root / "setpriv", 0o555)
    install(config / "orion-edge", root / "edge", 0o555)
    # Only copy distributions' runtime libraries. Never execute ldd on a guest.
    libs = subprocess.check_output(["ldd", "/usr/bin/setpriv"], text=True, timeout=5)
    shared = re.findall(r"(/[^\s]+) \(0x", libs)
    shared += ["/lib/x86_64-linux-gnu/libgcc_s.so.1", "/lib/x86_64-linux-gnu/libm.so.6"]
    for path in shared:
        install(path, root / path.lstrip("/"), 0o555)
    cfg = root / "run/orion-flash-config"
    install(config / "edge.json", cfg / "edge.json", 0o444)
    for role in ("edge", "ingress"):
        shutil.copytree(config / "tls" / role, cfg / "tls" / role)

    # Use the running runner's signed distribution kernel and matching modules.
    # Built-in drivers do not require a module. Include dependencies in order.
    for path in (root / "run", cfg, cfg / "tls"):
        path.chmod(0o755)
    kernel = Path("/boot") / ("vmlinuz-" + os.uname().release)
    install(kernel, work / "kernel", 0o400)
    seen = set()
    for name in ("virtio_pci", "virtio_net", "virtio_rng"):
        lines = subprocess.check_output(["modprobe", "--show-depends", name], text=True, timeout=5)
        for line in lines.splitlines():
            if not line.startswith("insmod "):
                continue
            path = line.split()[1]
            if path in seen:
                continue
            seen.add(path)
            dest = root / "modules" / f"{len(seen):03}.ko"
            if path.endswith(".ko"):
                install(path, dest, 0o444)
            else:
                decompress = {".zst": "zstd", ".xz": "xz", ".gz": "gzip"}[Path(path).suffix]
                with dest.open("xb") as out:
                    subprocess.run([decompress, "-dc", path], check=True, stdout=out, timeout=5)
    paths = sorted(str(p.relative_to(root)) for p in root.rglob("*"))
    archive = work / "initrd"
    with archive.open("xb") as out:
        subprocess.run(["cpio", "--quiet", "-o", "-H", "newc"], cwd=root, check=True,
                       input=("\n".join(paths) + "\n").encode(), stdout=out, timeout=20)
    shutil.rmtree(root)
    for path in (work / "kernel", archive):
        path.chmod(0o400)
        os.chown(path, VMM, VMM)
    os.chown(work, 0, VMM)
    work.chmod(0o710)


def wait_ready(proc):
    deadline = time.monotonic() + 35
    data = bytearray()
    while time.monotonic() < deadline and len(data) < 65536:
        if not select.select([proc.stdout], [], [], 0.5)[0]:
            continue
        part = os.read(proc.stdout.fileno(), 2048)
        if not part:
            break
        data.extend(part)
        found = re.search(rb"ORION_REMOTE_READY ([0-9a-f-]{36})\r*\n", data)
        if found:
            assert uuid.UUID(found[1].decode()) != uuid.UUID(Path("/proc/sys/kernel/random/boot_id").read_text().strip())
            return
    # The private key already exists in the image. Only report known markers.
    for marker in (b"proc", b"devices", b"drivers", b"network", b"edge"):
        if b"ORION_BOOT_" + marker in data:
            print("Reached edge boot stage", marker.decode())
    raise RuntimeError("Private edge kernel did not become ready")


@contextmanager
def boot(config):
    if not __debug__ or os.geteuid() != 0 or os.getenv("ORION_DISPOSABLE") != "github-hosted":
        raise RuntimeError("Disposable Linux KVM qualification only")
    with tempfile.TemporaryDirectory(dir="/run", prefix="orion-peer-") as folder:
        work = Path(folder)
        image(work, config)
        # The VMM has a separate UID, no inherited trust or disks, and a single
        # point-to-point tap. KVM is mandatory. There is no software fallback.
        cmd = LINK + ["setpriv", "--reuid", str(VMM), "--regid", str(VMM), "--groups", "kvm",
                      "--no-new-privs", "qemu-system-x86_64", "-nodefaults", "-no-reboot",
                      "-machine", "pc,accel=kvm", "-cpu", "host", "-m", "512", "-smp", "1",
                      "-display", "none", "-serial", "stdio",
                      "-sandbox", "on,obsolete=deny,elevateprivileges=deny,spawn=deny,resourcecontrol=deny",
                      "-kernel", "kernel", "-initrd", "initrd",
                      "-append", "console=ttyS0,115200n8 quiet panic=-1 rdinit=/init net.ifnames=0",
                      "-device", "virtio-rng-pci",
                      "-netdev", "tap,id=pair,ifname=oriontap,script=no,downscript=no",
                      "-device", "virtio-net-pci,netdev=pair,romfile="]
        with subprocess.Popen(cmd, cwd=work, stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                              env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin", "LC_ALL": "C"}) as proc:
            try:
                wait_ready(proc)
                print("PASS independent KVM edge kernel on a private link")
                yield proc
            finally:
                if proc.poll() is None:
                    proc.kill()
                proc.wait(timeout=5)


def resume(peer, token, pending):
    # Both network hops require distinct identities. The client is a
    # dedicated unprivileged process with no controller or node credentials.
    cmd = LINK + ["setpriv", "--reuid=60977", "--regid=60977", "--clear-groups",
                  "--no-new-privs", "/usr/bin/python3", "-I", "-u",
                  "/run/orion-flash-config/preview_live.py", "remote"]
    result = subprocess.run(cmd, cwd="/", env={"PATH": "/usr/sbin:/usr/bin:/sbin:/bin"},
                            input=json.dumps([token, pending]).encode(), stdout=subprocess.PIPE,
                            timeout=7, check=True)
    assert json.loads(result.stdout) is True
    out, _ = peer.communicate(b"stop\n", timeout=4)
    if peer.returncode != 0 or b"ORION_REMOTE_STOPPED" not in out.splitlines():
        raise RuntimeError("Remote edge did not shut down cleanly")


@contextmanager
def network(api):
    if not __debug__ or os.geteuid() != 0 or os.getenv("ORION_DISPOSABLE") != "github-hosted":
        raise RuntimeError("Disposable Linux KVM qualification only")
    run = api.run
    run("groupadd", "-g", str(VMM), "orion-peer")
    run("useradd", "-M", "-u", str(VMM), "-g", "orion-peer", "-s", "/usr/sbin/nologin", "orion-peer")
    tls = api.CONFIG / "tls"
    tls.mkdir(mode=0o700)
    run("ip", "netns", "add", NS)
    try:
        certs = runpy.run_path(str(HERE / "remote_certs.py"))
        certs["generate"](tls)
        certs["generate_ingress"](tls)
        for role, uid in [("node", NODE), ("client", 60977)]:
            for path in [tls / role, *(tls / role).iterdir()]:
                os.chown(path, uid, uid)
        tls.chmod(0o711)
        run(*LINK, "ip", "tuntap", "add", "dev", "oriontap", "mode", "tap", "user", str(VMM))
        run(*LINK, "ip", "addr", "add", "10.77.0.1/30", "dev", "oriontap")
        run(*LINK, "ip", "link", "set", "oriontap", "up")
        assert not run(*LINK, "ip", "route", "show", "default")
        yield
    finally:
        try:
            api.ctl("stop", api.API, check=False)
            run("ip", "netns", "delete", NS)
        finally:
            shutil.rmtree(tls)
