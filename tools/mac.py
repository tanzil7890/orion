"""Install or check Orion's native Apple Silicon development tools."""
import argparse
import hashlib
import os
from pathlib import Path
import platform
import shutil
import subprocess as sp
import sys
import tarfile
import tempfile

if sys.version_info < (3, 11):
    raise SystemExit("Use a native ARM64 Python 3.11 or newer")
import tomllib

ROOT = Path(__file__).resolve().parents[1]
BIN = ROOT / ".orion/bin"
HOST = "aarch64-apple-darwin"
GUEST = "aarch64-unknown-none"
# Official ARM64 release assets. Verify the archive before reading any member.
TOOLS = {
    "just": ("1.40.0", "casey/just/releases/download/1.40.0/just-1.40.0-aarch64-apple-darwin.tar.gz",
             "0fb2401a46409bdf574f42f92df0418934166032ec2bcb0fc7919b7664fdcc01", "just"),
    "buf": ("1.50.0", "bufbuild/buf/releases/download/v1.50.0/buf-Darwin-arm64",
            "4a215517d0bcb37c47b9178e2668d7651a7fef9a482cef482227ad09796cdfc0", None),
    "cargo-deny": ("0.22.3", "EmbarkStudios/cargo-deny/releases/download/0.22.3/cargo-deny-0.22.3-aarch64-apple-darwin.tar.gz",
                   "be9bf38764d7b87998a27cd1897e507161bd6ac18fca12609cb292b6853ba4c9",
                   "cargo-deny-0.22.3-aarch64-apple-darwin/cargo-deny"),
    "gitleaks": ("8.24.3", "gitleaks/gitleaks/releases/download/v8.24.3/gitleaks_8.24.3_darwin_arm64.tar.gz",
                 "b90f13bb8c90ab72083d9b0c842e39dafb82c0e5c3f872f407366b7a58909013", "gitleaks"),
}


def output(*args):
    return sp.check_output(args, text=True, timeout=20).strip()


def native(path):
    if not path:
        return False
    result = sp.run(["/usr/bin/lipo", "-archs", path], capture_output=True, text=True, timeout=10)
    return result.returncode == 0 and bool({"arm64", "arm64e"}.intersection(result.stdout.split()))


def matches(path, version):
    return native(path) and output(path, "--version").split()[-1:] == [version]


def install(name):
    version, asset, digest, member = TOOLS[name]
    dest = BIN / name
    if BIN.resolve() != BIN or dest.exists() or dest.is_symlink():
        raise SystemExit(f"Refusing to replace an existing tool or follow a link at {dest}")
    BIN.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=BIN) as tmp:
        binary = Path(tmp) / name
        download = Path(tmp) / "archive" if member else binary
        sp.run(["/usr/bin/curl", "-q", "--proto", "=https", "--proto-redir", "=https",
                "-fsSL", "--retry", "3", "--max-time", "180", "-o", download,
                f"https://github.com/{asset}"], check=True)
        with download.open("rb") as source:
            if hashlib.file_digest(source, "sha256").hexdigest() != digest:
                raise SystemExit(f"{name} release checksum mismatch")
        if member:
            with tarfile.open(download, "r:gz") as archive:
                entry = archive.getmember(member)
                if not entry.isfile():
                    raise SystemExit(f"Invalid {name} archive")
                with archive.extractfile(entry) as source, binary.open("xb") as target:
                    shutil.copyfileobj(source, target)
        binary.chmod(0o755)
        if not matches(binary, version):
            raise SystemExit(f"Unexpected {name} version or architecture")
        # Publish the verified file atomically, never overwriting an existing path.
        os.link(binary, dest)


def toolchain(version, components, target, setup):
    name = f"{version}-{HOST}"
    required = {f"{c}-{HOST}" for c in ["rustc", "cargo", "rust-std", *components]}
    if target:
        required.add(f"rust-std-{target}")

    def ready():
        if name not in {line.split()[0] for line in output("rustup", "toolchain", "list").splitlines()}:
            return False
        return required.issubset(output("rustup", "component", "list", "--installed",
                                        "--toolchain", name).splitlines())

    if not ready():
        if not setup:
            raise SystemExit(f"Missing {name} or required components. Run python3 tools/mac.py setup")
        args = ["rustup", "toolchain", "install", name, "--profile", "minimal", "--no-self-update"]
        if components:
            args.extend(["--component", ",".join(components)])
        if target:
            args.extend(["--target", target])
        sp.run(args, check=True)
        if not ready():
            raise SystemExit(f"Incomplete Rust toolchain {name}")
    for tool in ("rustc", "cargo"):
        details = output(tool, *([f"+{version}"] if target else []), "-vV").splitlines()
        if f"host: {HOST}" not in details or f"release: {version}" not in details:
            raise SystemExit(f"Expected {tool} {name}. Check PATH and Rust overrides")
    print("Rust and Cargo", name, target or ", ".join(components))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["setup", "doctor"])
    setup = parser.parse_args().command == "setup"
    if sys.platform != "darwin" or platform.machine() != "arm64" or os.geteuid() == 0:
        raise SystemExit("Use native ARM64 macOS and Python as a regular user without sudo")
    os.chdir(ROOT)
    os.environ["PATH"] = f"{BIN}:{os.environ['PATH']}"
    os.environ["RUSTUP_AUTO_INSTALL"] = "0"
    hv = output("/usr/sbin/sysctl", "-n", "kern.hv_support")
    print("macOS", platform.mac_ver()[0], "arm64, Python", platform.python_version(),
          "kern.hv_support =", hv, "free GiB", shutil.disk_usage(ROOT).free // 2**30)
    print("SDK", output("/usr/bin/xcrun", "--sdk", "macosx", "--show-sdk-path"))
    print(output("/usr/bin/xcrun", "clang", "--version").splitlines()[0])
    for tool in ("git", "rustup"):
        if not native(shutil.which(tool)):
            raise SystemExit(f"Install native ARM64 {tool} and check PATH")
    config = tomllib.loads((ROOT / "rust-toolchain.toml").read_text())["toolchain"]
    flash = tomllib.loads((ROOT / "third_party/upstreams.lock").read_text())["flash"]
    toolchain(config["channel"], config["components"], None, setup)
    toolchain(flash["toolchain"], [], GUEST, setup)
    for name, (version, *_) in TOOLS.items():
        if not matches(shutil.which(name), version):
            if not setup:
                raise SystemExit(f"Need ARM64 {name} {version}. Run python3 tools/mac.py setup")
            install(name)
        print(name, version, shutil.which(name))
    if hv != "1":
        if not setup:
            raise SystemExit("Hardware virtualization unavailable. Native Flash execution is blocked")
        print("Build tools only. Native Flash execution requires kern.hv_support=1")
    else:
        print("Native prerequisites present. Run just flash-mac to verify real VM execution")


if __name__ == "__main__":
    try:
        main()
    except (OSError, sp.SubprocessError, tarfile.TarError, KeyError) as error:
        raise SystemExit(f"Mac prerequisite check failed: {error}") from None
