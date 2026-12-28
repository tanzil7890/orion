"""Check tracked product text without repeating vendor names in findings."""
from pathlib import Path
from hashlib import sha256
import re
import subprocess

denied = set(Path("tools/ci/reserved.sha256").read_text().splitlines())
failures = []
for name in subprocess.check_output(["git", "ls-files", "-z"]).decode().split("\0"):
    if not name or name in {"Cargo.lock", "THIRD_PARTY_NOTICES.md"} or name.startswith("third_party/"):
        continue
    path = Path(name)
    if not path.is_file():
        continue
    words = set(re.findall(rb"[a-z]+", (name.encode()+b"\n"+path.read_bytes()).lower()))
    if any(sha256(word).hexdigest() in denied for word in words):
        failures.append(name)
if failures:
    raise SystemExit(f"Reserved engine token in {len(failures)} tracked file(s)")
