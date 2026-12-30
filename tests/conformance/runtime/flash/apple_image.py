"""Build and validate the freestanding ARM64 Flash guest as data."""
import hashlib
import os
from pathlib import Path
import struct
import subprocess
import sys

from build import APPLE_OUT, ARM, MAC, PIN, ROOT, cargo, require, verify_lock


def check_elf(data):
    require(64 <= len(data) <= 1536 * 1024 and data[:6] == b"\x7fELF\x02\x01"
            and struct.unpack_from("<HH", data, 16) == (3, 183), "Expected ARM64 PIE guest")
    entry, ph, sh = struct.unpack_from("<QQQ", data, 24)
    ps, pn, ss, sn = struct.unpack_from("<HHHH", data, 54)
    require(ps == 56 and ss == 64 and 0 < pn < 128 and 0 < sn < 512
            and ph + ps*pn <= len(data) and sh + ss*sn <= len(data), "Invalid ELF tables")
    loads = []
    for i in range(pn):
        kind, flags, off, start, _, size, length, _ = struct.unpack_from("<II6Q", data, ph+i*ps)
        require(kind != 3, "Guest requests an interpreter")
        if kind == 1:
            require(flags & 3 != 3 and 0 < size <= length and off+size <= len(data),
                    "Unsafe or malformed guest segment")
            require(not any(a < start+length and start < b for a, b, _ in loads),
                    "Overlapping guest segments")
            loads.append((start, start+length, flags))
    require(any(a <= entry < b and f & 1 for a, b, f in loads), "Invalid entry point")
    # Bare-metal Rust needs relocations in read-only data. Only relative data
    # relocations are permitted. Never accept a relocation into guest code.
    count = 0
    for i in range(sn):
        _, kind, _, _, off, size, _, _, _, stride = struct.unpack_from("<II4QII2Q", data, sh+i*ss)
        require(kind not in (9, 19), "Unexpected guest relocation table")
        if kind == 4:
            require(stride == 24 and size % stride == 0 and off+size <= len(data),
                    "Malformed relocation table")
            for pos in range(off, off+size, stride):
                addr, info = struct.unpack_from("<QQ", data, pos)
                require(info == 1027 and any(a <= addr and addr+8 <= b and not f & 1
                        for a, b, f in loads), "Unsupported guest relocation")
                count += 1
    require(count > 0, "Missing relative relocations")


def compiler_host():
    details = subprocess.check_output(["rustc", "+" + PIN["toolchain"], "-vV"],
                                      timeout=30, text=True).splitlines()
    host = next((line[6:] for line in details if line.startswith("host: ")), "")
    require((sys.platform, host) in {("darwin", MAC), ("linux", "x86_64-unknown-linux-gnu")}
            and "release: " + PIN["toolchain"] in details,
            "Use the pinned native toolchain for this builder")
    return host


def build_guest():
    host = compiler_host()
    guest = APPLE_OUT / "guest"
    verify_lock(guest)
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    flags = ["-Crelocation-model=pic", "-Clink-arg=-pie", "-Clink-arg=-eentrypoint",
             "-Clink-arg=-znostart-stop-gc", f"--remap-path-prefix={home}=/cargo",
             f"--remap-path-prefix={guest}=/guest"]
    cargo(guest, "rustc", "--frozen", "--target", ARM, "--release",
          "--bin", "orion-flash-guest", "--", "-Clink-arg=-znotext",
          CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TARGET_DIR=str(guest/"target"))
    image = guest / "target" / ARM / "release/orion-flash-guest"
    data = image.read_bytes()
    check_elf(data)
    digest = hashlib.sha256(data).hexdigest()
    print("ARM64 guest SHA-256", digest, "bytes", len(data), "builder", host)
    require(os.fsencode(home) not in data and os.fsencode(ROOT) not in data,
            "Build paths found in ARM64 guest")
    sums = (ROOT / "third_party/checksums/flash-apple.sha256").read_text().splitlines()
    require(f"{digest}  {host}/guest/orion-flash-guest" in sums, "ARM64 guest digest mismatch")
    return image
