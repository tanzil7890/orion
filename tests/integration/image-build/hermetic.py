"""Stage only the fixed project and reviewed registry entries. Never copy Cargo home."""
import hashlib
import os
from pathlib import Path
import re
import runpy
import shutil
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[3]
SPARSE = "index.crates.io-1949cf8c6b5b557f"
SOURCE = "registry+https://github.com/rust-lang/crates.io-index"


def index_path(name):
    if not re.fullmatch("[a-z0-9_-]{1,64}", name):
        raise ValueError("invalid registry package name")
    if len(name) <= 2:
        return Path(str(len(name))) / name
    if len(name) == 3:
        return Path("3") / name[0] / name
    return Path(name[:2]) / name[2:4] / name


def copy(src, dest, checksum=None):
    if not src.is_file() or src.is_symlink():
        raise ValueError("missing or non-regular build input")
    dest.parent.mkdir(parents=True, exist_ok=True)
    shutil.copyfile(src, dest)
    if checksum and hashlib.sha256(dest.read_bytes()).hexdigest() != checksum:
        raise ValueError("incorrect registry archive checksum")
    dest.chmod(0o644)


def registry(source, dest, packages):
    # Frozen Cargo extracts the archives itself. Reusing an expanded source
    # tree would admit untracked edits and additional build inputs.
    index = Path("index") / SPARSE
    copy(source / index / "config.json", dest / index / "config.json")
    for entry in packages:
        name, version = entry["name"], entry["version"]
        if name == "orion-flash-guest" and "source" not in entry:
            continue
        if (entry.get("source") != SOURCE
                or not re.fullmatch("[0-9][a-zA-Z0-9.+-]{0,63}", version)
                or not re.fullmatch("[0-9a-f]{64}", entry.get("checksum", ""))):
            raise ValueError("unlocked package")
        record = index / ".cache" / index_path(name)
        archive = Path("cache") / SPARSE / f"{name}-{version}.crate"
        copy(source / record, dest / record)
        copy(source / archive, dest / archive, entry["checksum"])


def stage(root):
    build = runpy.run_path(str(ROOT / "tests/conformance/runtime/flash/build.py"))
    guest = build["OUT"] / "guest"
    build["verify_lock"](guest)
    for name in ("Cargo.lock", "Cargo.toml", "src/main.rs"):
        copy(guest / name, root / "guest" / name)
    packages = tomllib.loads((root / "guest/Cargo.lock").read_text())["package"]
    source = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    registry(source / "registry", root / "registry", packages)
    copy(ROOT / "deploy/images/flash-guests/build.sh", root / "build.sh")
    # Same recipe and path remapping as the conventional build. This new
    # workspace is mounted at /guest and has no alternate cargo config.
    flags = build["RUSTFLAGS"] + " --remap-path-prefix=/work/cargo=/cargo --remap-path-prefix=/guest=/guest"
    (root / "flags").write_text(flags + "\n")


if __name__ == "__main__":
    stage(Path(sys.argv[1]))
