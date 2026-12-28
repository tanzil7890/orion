"""Read the fixed guest from the checkout filesystem without executing it."""
import hashlib
import json
import math
import os
from pathlib import Path
import tempfile
import time

IMAGE = Path("target/flash/guest/target/x86_64-unknown-none/release/orion-flash-guest")


def quantiles(times):
    return [sorted(times)[math.ceil(len(times)*p/100)-1] for p in [50, 95, 99]]


def measure(path, digest):
    start = time.monotonic_ns()
    data = path.read_bytes()
    read = time.monotonic_ns()
    actual = hashlib.sha256(data).hexdigest()
    end = time.monotonic_ns()
    if actual != digest:
        raise ValueError("staged guest mismatch")
    return read-start, end-read


def main():
    expected, = [row.split()[0] for row in Path("third_party/checksums/flash.sha256").read_text().splitlines()
                 if row.endswith("  guest/orion-flash-guest")]
    staged, warm, check = [], [], []
    with tempfile.TemporaryDirectory(dir="target/flash") as tmp:
        path = Path(tmp)/"guest.bin"
        with path.open("xb") as dest:
            dest.write(IMAGE.read_bytes())
            dest.flush()
            os.fsync(dest.fileno())
            for _ in range(101):
                # Advisory eviction only for this test's private, clean file.
                os.posix_fadvise(dest.fileno(), 0, 0, os.POSIX_FADV_DONTNEED)
                read, verify = measure(path, expected)
                staged.append(read)
                check.append(verify)
                warm.append(measure(path, expected)[0])
    print("ORION_DISK", json.dumps({"n": len(warm), "advised_ns": quantiles(staged),
          "cached_ns": quantiles(warm), "digest_ns": quantiles(check)}))


if __name__ == "__main__":
    main()
