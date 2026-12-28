"""Generate a dependency inventory from Cargo's resolved package metadata."""
import json
from pathlib import Path
import subprocess
import sys

metadata = json.loads(subprocess.check_output(
    ["cargo", "metadata", "--locked", "--all-features", "--format-version", "1"]))
lines = ["# Third-party notices", "",
         "Resolved third-party Rust packages across all development targets. "
         "These packages are unmodified. See Cargo.lock for checksums. No guest "
         "or third-party engine binaries ship with the development build. "
         "Collect full redistribution texts before packaging a release.", "",
         "| Package | Version | Declared license |", "| --- | --- | --- |"]
for p in sorted(metadata["packages"],key=lambda p:(p["name"],p["version"])):
    if p["source"] is None:
        continue
    name,version=p["name"],p["version"]
    license=p["license"] or p["license_file"]
    if not license:
        raise SystemExit(f"Missing license for {name}")
    lines.append(f"| [{name}](https://crates.io/crates/{name}/{version}) | {version} | {license} |")
target=Path("THIRD_PARTY_NOTICES.md")
inventory="\n".join(lines)+"\n"
if sys.argv[1:]==["write"]:
    target.write_text(inventory)
elif target.read_text()!=inventory:
    raise SystemExit("Dependency inventory is stale. Run just generate")
