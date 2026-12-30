"""Build, sign and run a local Flash VM on native Apple Silicon."""
import argparse
import os
from pathlib import Path
import platform
import plistlib
import resource
import stat
import subprocess as sp
import sys
import tempfile

if sys.version_info < (3, 11):
    raise SystemExit("Use Python 3.11 or newer.")
from build import ADAPTER, APPLE_OUT, MAC, PIN, ROOT, cargo, require, stage, verify_lock
from apple_image import build_guest

SIGN = "/usr/bin/codesign"
SUPPORT = ["/usr/sbin/sysctl", "-n", "kern.hv_support"]
DENIAL = b"Flash refused unavailable Apple hypervisor\n"


def native():
    require(sys.platform == "darwin" and platform.machine() == "arm64",
            "Flash requires a native ARM64 macOS terminal and Python")
    require(os.geteuid() != 0, "Run as your normal Mac user without sudo")
    value = sp.check_output(SUPPORT, timeout=5).strip()
    require(value in (b"0", b"1"), "Unknown Apple virtualization capability")
    return value == b"1"


def check_entitlements(raw):
    permissions = plistlib.loads(raw)
    require(isinstance(permissions, dict) and len(permissions) == 1
            and permissions.get("com.apple.security.hypervisor") is True,
            "Unexpected entitlements on Flash host")


def build_host(image):
    work = APPLE_OUT / "host"
    verify_lock(work)
    for op in ("test", "build"):
        cargo(work, op, "--frozen", "--release", "--target", MAC,
              ORION_GUEST=str(image), CARGO_TARGET_DIR=str(work/"target"))
    host = work / "target" / MAC / "release/orion-flash-host"
    plist = ADAPTER / "apple/entitlements.plist"
    check_entitlements(plist.read_bytes())
    sp.run([SIGN, "--force", "--sign", "-", "--timestamp=none", "--entitlements",
            str(plist), str(host)], check=True, timeout=30)
    sp.run([SIGN, "--verify", "--strict", str(host)], check=True, timeout=10)
    check_entitlements(sp.check_output([SIGN, "-d", "--entitlements", "-", str(host)], timeout=10))
    print("PASS native host unit tests, build, signature and hypervisor entitlement")
    return host


def module_bytes(path):
    fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
    with os.fdopen(fd, "rb") as file:
        info = os.fstat(fd)
        require(stat.S_ISREG(info.st_mode) and 8 <= info.st_size <= 2048,
                "Use a regular Wasm file of 8 to 2048 bytes")
        data = file.read(2049)
        require(len(data) == info.st_size, "Module size changed while reading")
        return data


def launch(host, *, arg=None, data=b"", denied=False):
    argv = ["verify"] if arg is None else ["run", str(arg)]
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="orion-flash-") as tmp:
        result = sp.run([str(host), *argv], cwd=tmp, env={"PATH": "/usr/bin:/bin", "TMPDIR": tmp},
                        input=data, capture_output=True, timeout=30)
    if denied:
        require(result.returncode == 3 and result.stdout == b"" and result.stderr == DENIAL,
                "Expected explicit refusal without virtualization")
        print("PASS signed host refused missing hardware. VM execution remains unverified.")
        return
    if result.returncode != 0:
        sys.stderr.buffer.write(result.stderr[:512])
        raise SystemExit(f"Flash host failed with exit {result.returncode}")
    sys.stdout.buffer.write(result.stdout)
    sys.stdout.flush()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, help="Use existing verified crate cache offline")
    modes = parser.add_subparsers(dest="mode", required=True)
    for name in ("resolve", "guest", "build", "verify", "ci"):
        modes.add_parser(name)
    run = modes.add_parser("run")
    run.add_argument("module", type=Path)
    run.add_argument("arg", type=int)
    args = parser.parse_args()
    available = False
    data = b""
    if args.mode not in ("guest", "resolve"):
        available = native()
        if args.mode in ("verify", "run"):
            require(available, "No hardware virtualization. Local Flash execution refused.")
        if args.mode == "run":
            require(-(2**31) <= args.arg < 2**31, "Argument must fit i32")
            data = module_bytes(args.module)
        sp.run(["/usr/bin/xcrun", "--sdk", "macosx", "--show-sdk-path"], check=True, timeout=15)
        print("macOS", platform.mac_ver()[0], "arm64 kern.hv_support", int(available))
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"):
        os.environ.pop(key, None)
    print("Preparing pinned Flash inputs with Rust", PIN["toolchain"])
    stage("guest", args.cache, apple=True)
    if args.mode != "guest":
        stage("host", args.cache, apple=True)
    if args.mode == "resolve":
        return
    image = build_guest()
    if args.mode == "guest":
        return
    host = build_host(image)
    if args.mode == "build":
        return
    if args.mode == "run":
        launch(host, arg=args.arg, data=data)
        return
    if not available:
        launch(host, denied=True)
        return
    revision = sp.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    launch(host)
    print("PASS native Apple Silicon Flash VM", revision)


if __name__ == "__main__":
    try:
        main()
    except (OSError, sp.SubprocessError, plistlib.InvalidFileException) as error:
        raise SystemExit(f"Flash setup or execution failed: {error}") from None
