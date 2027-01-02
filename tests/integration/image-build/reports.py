"""Collect private Linux qualification evidence outside the build and VM units.

The trusted workflow owns the checkout, logs and ephemeral output directory.
These reports alone grant no permission to sign, publish or execute.
"""
from hashlib import sha256
import json
import os
from pathlib import Path
import platform
import re
import stat
import subprocess
import tomllib
from urllib.parse import quote

ROOT = Path(__file__).resolve().parents[3]
LIMIT = 512 * 1024
REGISTRY = "registry+https://github.com/rust-lang/crates.io-index"
TARGETS = {"guest": "x86_64-unknown-none", "host": "x86_64-unknown-linux-gnu"}
GUEST = "guest/target/x86_64-unknown-none/release/orion-flash-guest"
HOST = "host/target/release/orion-flash-host"
HERMETIC = "PASS hermetic offline Flash guest reproduced pinned SHA-256 "
WARM = ("PASS Flash template pre-capture memory scan, clean clones, "
        "new identities and altered input refusal SHA-256 ")


def require(condition):
    if not condition:
        raise ValueError("missing, invalid or inconsistent image evidence")


def digest(data):
    return "sha256:" + sha256(data).hexdigest()


def canonical(report):
    data = json.dumps(report, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()
    require(0 < len(data) <= LIMIT)
    return data


def read(path, limit=LIMIT):
    info = path.lstat()
    require(stat.S_ISREG(info.st_mode) and 0 < info.st_size <= limit)
    with path.open("rb") as stream:
        data = stream.read(info.st_size + 1)
    require(len(data) == info.st_size)
    return data


def pinned(root, work):
    checksums = read(root / "third_party/checksums/flash.sha256").decode().splitlines()
    inputs = {role + "/Cargo.lock": read(work / role / "Cargo.lock") for role in TARGETS}
    inputs["guest/orion-flash-guest"] = read(work / GUEST, 1536 * 1024)
    expected = [sha256(data).hexdigest() + "  " + name for name, data in inputs.items()]
    require(sorted(checksums) == sorted(expected))
    return inputs


def inventory(locks):
    components, edges = [], []
    for role in TARGETS:
        packages = tomllib.loads(locks[role + "/Cargo.lock"].decode())["package"]
        refs = {}
        names = {}
        for package in packages:
            name, version = package["name"], package["version"]
            require(re.fullmatch("[a-zA-Z0-9_-]{1,64}", name)
                    and re.fullmatch("[0-9][a-zA-Z0-9.+-]{0,63}", version))
            ref = f"{role}:{name}@{version}"
            require((name, version) not in refs)
            refs[name, version] = ref
            names.setdefault(name, []).append(ref)
            root = name == f"orion-flash-{role}"
            component = {"type": "application" if root else "library", "name": name,
                         "version": version, "bom-ref": ref}
            if "source" in package:
                require(not root and package["source"] == REGISTRY
                        and re.fullmatch("[a-f0-9]{64}", package.get("checksum", "")))
                component["hashes"] = [{"alg": "SHA-256", "content": package["checksum"]}]
                component["purl"] = f"pkg:cargo/{name}@{quote(version, safe='')}"
            else:
                require(name.startswith("orion-") and "checksum" not in package)
            components.append(component)
        require(len(names.get(f"orion-flash-{role}", [])) == 1)
        for package in packages:
            deps = []
            for label in package.get("dependencies", []):
                parts = label.split()
                if len(parts) == 1:
                    require(len(names.get(label, [])) == 1)
                    deps.append(names[label][0])
                else:
                    require(len(parts) == 2 and tuple(parts) in refs)
                    deps.append(refs[tuple(parts)])
            ref = refs[package["name"], package["version"]]
            edges.append({"ref": ref, "dependsOn": sorted(deps)})
    return {"bomFormat": "CycloneDX", "specVersion": "1.6", "version": 1,
            "components": sorted(components, key=lambda c: c["bom-ref"]),
            "dependencies": sorted(edges, key=lambda d: d["ref"])}


def audit_summary(lines, lock, target):
    # Preserve counts only. Diagnostic text may include local file paths.
    records = [json.loads(line) for line in lines.splitlines() if line.strip()]
    summaries = [r["fields"] for r in records if r["type"] == "summary"]
    require(len(summaries) == 1)
    summary = summaries[0]
    require(set(summary) == {"advisories", "bans", "licenses", "sources"})
    for item in summary.values():
        for field in ("errors", "warnings"):
            require(type(item[field]) is int and item[field] >= 0)
    errors = sum(s["errors"] for s in summary.values())
    require(errors == 0 and summary["advisories"]["warnings"] == 0)
    return {"target": target, "lock": digest(lock), "errors": errors,
            "advisory_warnings": summary["advisories"]["warnings"],
            "warnings": sum(s["warnings"] for s in summary.values())}


def audit(root, work, locks, toolchain):
    policy = root / "deny.toml"
    env = {k: os.environ[k] for k in ("PATH", "HOME", "CARGO_HOME", "RUSTUP_HOME") if k in os.environ}
    env["RUSTUP_TOOLCHAIN"] = toolchain

    def run(*args):
        return subprocess.run(["cargo", "deny", *args], cwd=root, env=env, check=True,
                              stdin=subprocess.DEVNULL, capture_output=True, timeout=180)

    scanner = run("--version").stdout.decode().strip()
    require(scanner == "cargo-deny 0.22.3")
    result = {"version": 1, "scanner": scanner, "scope": "locked-cargo-graphs",
              "policy": digest(read(policy))}
    for role, target in TARGETS.items():
        out = run("--config", policy, "--format", "json", "--locked",
                  "--manifest-path", work / role / "Cargo.toml", "--target", target,
                  "check", "--hide-inclusion-graph", "--show-stats")
        lock = locks[role + "/Cargo.lock"]
        require(read(work / role / "Cargo.lock") == lock and digest(read(policy)) == result["policy"])
        result[role] = audit_summary(out.stderr, lock, target)
    return result


def compatibility(work, guest, snapshot):
    for log, prefix, pin in [("hermetic.log", HERMETIC, guest), ("warm.log", WARM, snapshot)]:
        proof = read(work / log).decode().splitlines()
        require(proof == [prefix + pin.removeprefix("sha256:")])
    return {"version": 1, "guest": guest, "snapshot": snapshot, "backend": "flash.v2",
            "abi": 2, "architecture": "x86_64", "hardware": "kvm", "hermetic": True,
            "memory_scan": True, "clean_clones": True, "fresh_identities": True,
            "altered_input_refused": True}


def collect(root, revision):
    require(re.fullmatch("[0-9a-f]{40}", revision))
    work = root / "target/flash"
    locks = pinned(root, work)
    upstreams = read(root / "third_party/upstreams.lock")
    pin = tomllib.loads(upstreams.decode())["flash"]
    require(pin["toolchain"] == "1.95.0" and pin["version"] == "0.20.0"
            and re.fullmatch("[0-9a-f]{40}", pin["commit"]))
    source = read(root / "guests/flash-component/main.rs")
    require(read(work / "guest/src/main.rs") == source)
    guest = digest(locks["guest/orion-flash-guest"])
    snapshot = digest(read(work / "warm.snapshot", 48 * 1024 * 1024))
    reports = {"sbom": canonical(inventory(locks)),
               "compatibility": canonical(compatibility(work, guest, snapshot)),
               "vulnerabilities": canonical(audit(root, work, locks, pin["toolchain"]))}
    expected = sha256(reports["sbom"]).hexdigest() + "  sbom.json\n"
    require(read(root / "third_party/checksums/flash-sbom.sha256") == expected.encode())
    reports["provenance"] = canonical({
        "version": 1, "guest": guest, "snapshot": snapshot, "source": digest(source),
        "guest_lock": digest(locks["guest/Cargo.lock"]), "host_lock": digest(locks["host/Cargo.lock"]),
        "upstreams": digest(upstreams), "revision": revision, "toolchain": pin["toolchain"],
        "upstream_commit": pin["commit"], "adapter": pin["version"],
        "host": digest(read(work / HOST, 256 * 1024 * 1024)),
        **{name: digest(data) for name, data in reports.items()},
    })
    return reports


def main():
    require(os.environ.get("RUNNER_ENVIRONMENT") == "github-hosted"
            and platform.system() == "Linux" and platform.machine() == "x86_64"
            and os.geteuid() != 0)
    revision = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=ROOT).decode().strip()
    require(revision == os.environ.get("GITHUB_SHA"))
    subprocess.run(["git", "diff", "--quiet", "HEAD"], cwd=ROOT, check=True)
    reports = collect(ROOT, revision)
    for name, data in reports.items():
        path = ROOT / "target/flash" / (name + ".json")
        with os.fdopen(os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600), "wb") as stream:
            stream.write(data)
    print("PASS pinned Flash SBOM, locked dependency audits, KVM compatibility and provenance")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, KeyError, TypeError, OSError, subprocess.SubprocessError):
        raise SystemExit("Image evidence refused") from None
