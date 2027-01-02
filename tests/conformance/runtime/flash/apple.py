"""Build, sign and run a local Flash VM on native Apple Silicon."""
import argparse
from contextlib import contextmanager
import fcntl
import os
from pathlib import Path
import platform
import plistlib
import re
import resource
import shutil
import stat
import subprocess as sp
import sys
import tempfile
from time import perf_counter

if sys.version_info < (3, 11):
    raise SystemExit("Use Python 3.11 or newer.")
from build import ADAPTER, APPLE_OUT, MAC, PIN, ROOT, cargo, require, stage, verify_lock
from apple_image import build_guest
from apple_benchmark import benchmark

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


def build_host(image, *, private=None):
    work = APPLE_OUT / "host"
    verify_lock(work)
    start = perf_counter()
    for op in ("test", "build"):
        cargo(work, op, "--frozen", "--release", "--target", MAC,
              ORION_GUEST=str(image), CARGO_TARGET_DIR=str(work/"target"))
    print(f"Host tests and build {(perf_counter()-start)*1000:.1f} ms")
    start = perf_counter()
    host = work / "target" / MAC / "release/orion-flash-host"
    if private is not None:
        # A long-running listener must keep the exact verified executable
        # even if the checkout or Cargo output changes during its lifetime.
        host = Path(shutil.copyfile(host, private / host.name))
        host.chmod(0o700)
    plist = ADAPTER / "apple/entitlements.plist"
    check_entitlements(plist.read_bytes())
    sp.run([SIGN, "--force", "--sign", "-", "--timestamp=none", "--entitlements",
            str(plist), str(host)], check=True, timeout=30)
    sp.run([SIGN, "--verify", "--strict", str(host)], check=True, timeout=10)
    # Recent codesign defaults to a human-readable dictionary on stdout.
    # Request the signed XML explicitly so every key and type is checked.
    with tempfile.TemporaryDirectory(prefix="orion-signature-") as tmp:
        signed = Path(tmp) / "signed.plist"
        sp.run([SIGN, "-d", "--entitlements", str(signed), "--xml", str(host)],
               check=True, timeout=10)
        check_entitlements(signed.read_bytes())
    print(f"Signing and verification {(perf_counter()-start)*1000:.1f} ms")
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


@contextmanager
def worker_context():
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    with tempfile.TemporaryDirectory(prefix="orion-flash-") as tmp:
        yield tmp, {"PATH": "/usr/bin:/bin", "TMPDIR": tmp}


def launch(host, *, arg=None, data=b"", denied=False, http_request=False):
    argv = ["verify"] if arg is None else ["run", str(arg)]
    with worker_context() as (tmp, env):
        # During HTTP drain, Ctrl+C should reach only the listener. The
        # launcher still enforces the same hard worker timeout and reaping.
        result = sp.run([str(host), *argv], cwd=tmp, env=env, start_new_session=http_request,
                        input=data, capture_output=True, timeout=30)
    if denied:
        require(result.returncode == 3 and result.stdout == b"" and result.stderr == DENIAL,
                "Expected explicit refusal without virtualization")
        print("PASS signed host refused missing hardware. VM execution remains unverified.")
        return
    if result.returncode != 0:
        if (http_request and arg is not None and result.returncode == 1 and not result.stdout
                and result.stderr == b"Flash refused module rejected\n"):
            return None
        if not http_request:
            sys.stderr.buffer.write(result.stderr[:512])
        raise SystemExit(f"Flash host failed with exit {result.returncode}")
    if arg is not None:
        require(re.fullmatch(rb"-?(?:0|[1-9][0-9]{0,9})\n", result.stdout)
                and -(2**31) <= int(result.stdout) < 2**31, "Invalid host result")
    else:
        require(result.stdout.startswith(b"PASS Flash boot,") and b"Wasm=42\n" in result.stdout,
                "Missing Flash VM verification")
    return result.stdout


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--cache", type=Path, help="Use existing verified crate cache offline")
    modes = parser.add_subparsers(dest="mode", required=True)
    for name in ("resolve", "guest", "build", "verify", "ci", "serve"):
        modes.add_parser(name)
    modes.add_parser("benchmark").add_argument("samples", type=int, nargs="?", default=300)
    run = modes.add_parser("run")
    run.add_argument("module", type=Path)
    run.add_argument("arg", type=int)
    args = parser.parse_args()
    if args.mode == "serve":
        from apple_http import Settings
        resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
        args.service = Settings.load()
    if args.mode == "benchmark":
        require(1 <= args.samples <= 1000, "Use 1 to 1000 VM samples")
    available = False
    data = b""
    if args.mode not in ("guest", "resolve"):
        available = native()
        if args.mode in ("verify", "run", "benchmark", "serve"):
            require(available, "No hardware virtualization. Local Flash execution refused.")
        if args.mode == "run":
            require(-(2**31) <= args.arg < 2**31, "Argument must fit i32")
            data = module_bytes(args.module)
        sp.run(["/usr/bin/xcrun", "--sdk", "macosx", "--show-sdk-path"], check=True, timeout=15)
        print("macOS", platform.mac_ver()[0], "arm64 kern.hv_support", int(available))
    for key in ("RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"):
        os.environ.pop(key, None)
    APPLE_OUT.mkdir(parents=True, exist_ok=True)
    with (APPLE_OUT / "session.lock").open("a") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError:
            raise SystemExit("A Flash build or run is already active in this checkout") from None
        execute(args, available, data)


def execute(args, available, data):
    print("Preparing pinned Flash inputs with Rust", PIN["toolchain"])
    start = perf_counter()
    stage("guest", args.cache, apple=True)
    if args.mode != "guest":
        stage("host", args.cache, apple=True)
    if args.mode == "resolve":
        return
    print(f"Dependency preparation {(perf_counter()-start)*1000:.1f} ms")
    start = perf_counter()
    image = build_guest()
    print(f"Guest build and validation {(perf_counter()-start)*1000:.1f} ms")
    if args.mode == "guest":
        return
    if args.mode == "serve":
        from apple_http import serve
        require(available, "No hardware virtualization. Local Flash execution refused.")
        with tempfile.TemporaryDirectory(prefix="orion-flash-http-") as tmp:
            host = build_host(image, private=Path(tmp))
            # Require hardware boot and the full bounded ABI before binding.
            print(launch(host).decode("ascii"), end="")
            serve(args.service, lambda arg, data: launch(host, arg=arg, data=data, http_request=True))
        return
    host = build_host(image)
    if args.mode == "build":
        return
    if args.mode == "run":
        print(int(launch(host, arg=args.arg, data=data)))
        return
    if not available:
        launch(host, denied=True)
        return
    revision = sp.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT, text=True).strip()
    if sp.check_output(["git", "status", "--porcelain"], cwd=ROOT):
        revision += " (working tree modified)"
    if args.mode == "benchmark":
        print("Native Apple Silicon Flash benchmark", revision)
        benchmark(host, args.samples, worker_context)
        return
    print(launch(host).decode("ascii"), end="")
    # Start a second process via the public stdin path. A fresh counter must
    # contribute zero to run(-41, counter) even after the previous rewind.
    add = bytes.fromhex("0061736d0100000001070160027f7f017f030201000707010372756e0000"
                        "0a09010700200020016a0b")
    require(launch(host, arg=-41, data=add) == b"-41\n", "Fresh VM counter or argument mismatch")
    print("PASS fresh VM over stdin, Wasm=-41")
    print("PASS native Apple Silicon Flash VM", revision)


if __name__ == "__main__":
    try:
        main()
    except (OSError, sp.SubprocessError, plistlib.InvalidFileException) as error:
        raise SystemExit(f"Flash setup or execution failed: {error}") from None
