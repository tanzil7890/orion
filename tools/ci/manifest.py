"""Build an unsigned development manifest from a clean checkout."""
import hashlib
import json
from pathlib import Path
import subprocess

def output(*args):
    return subprocess.check_output(args, text=True).strip()

if output("git", "status", "--porcelain"):
    raise SystemExit("Commit or isolate working changes before making a manifest")
binary = Path("target/release/orion-control")
version = Path("VERSION").read_text().strip()
if output(str(binary), "--version") != "orion-control " + version:
    raise SystemExit("Product version mismatch")
target = next(x[6:] for x in output("rustc", "-vV").splitlines() if x.startswith("host: "))
manifest = {"artifact": f"orion-control-{version}-{target}", "version": version,
            "revision": output("git", "rev-parse", "HEAD"), "signed": False,
            "sha256": hashlib.sha256(binary.read_bytes()).hexdigest(),
            "lock_sha256": hashlib.sha256(Path("Cargo.lock").read_bytes()).hexdigest()}
Path("target/development.json").write_text(json.dumps(manifest, indent=2) + "\n")
