"""Resolve original registry artifacts and reproduce two locked, temporary builds."""
import argparse
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import ssl
import subprocess
import sys
import tarfile
import tomllib
import urllib.request

ROOT = Path(__file__).resolve().parents[4]
OUT = ROOT / "target" / "flash"
APPLE_OUT = OUT.with_name("flash-apple")
ARM = "aarch64-unknown-none"
MAC = "aarch64-apple-darwin"
PIN = tomllib.loads((ROOT / "third_party/upstreams.lock").read_text())["flash"]
ADAPTER = ROOT / "crates/orion-runtime-flash"
TARGET = "x86_64-unknown-none"
RUSTFLAGS = ("-Ccode-model=small -Crelocation-model=pic -Clink-arg=-pie "
             "-Clink-arg=-eentrypoint -Clink-arg=-znostart-stop-gc")


def require(ok, message):
    if not ok:
        raise SystemExit(message)


def registry_context():
    # Some native Python installers leave both OpenSSL trust paths empty.
    # Keep explicit overrides and use the system CA bundle only in that case.
    if sys.platform == "darwin" and not {"SSL_CERT_FILE", "SSL_CERT_DIR"} & os.environ.keys():
        paths = ssl.get_default_verify_paths()
        if not paths.cafile and not paths.capath:
            return ssl.create_default_context(cafile="/etc/ssl/cert.pem")
    return None


def download(url):
    req = urllib.request.Request(url, headers={"User-Agent": "Orion-qualification"})
    with urllib.request.urlopen(req, timeout=30, context=registry_context()) as response:
        data = response.read(2 ** 21 + 1)
    require(len(data) <= 2 ** 21, "oversized registry response")
    return data


def artifact(role, cache):
    spec = PIN[role]
    if cache:
        paths = cache.glob(f"*-{spec['suffix']}-{PIN['version']}.crate")
        raw = next((p.read_bytes() for p in paths
                    if hashlib.sha256(p.read_bytes()).hexdigest() == spec["archive"]), None)
        require(raw is not None, f"missing verified {role} archive")
    else:
        record = os.environ.get("ORION_SOURCE_RECORD")
        source = json.loads(Path(record).read_bytes() if record else download(PIN["source"]))
        require(str(source["id"]) == PIN["source"].split("/")[-1], "source identity")
        require(re.fullmatch("[a-z0-9-]+", source["name"]), "invalid package prefix")
        name = f"{source['name']}-{spec['suffix']}"
        raw = download(f"{PIN['registry']}/{name}/{name}-{PIN['version']}.crate")
    require(hashlib.sha256(raw).hexdigest() == spec["archive"], "archive checksum")
    with tarfile.open(fileobj=io.BytesIO(raw), mode="r:gz") as crate:
        def read(name):
            matches = [m for m in crate if m.isfile() and m.name.split("/")[1:] == [name]]
            require(len(matches) == 1 and matches[0].size < 2 ** 20, "crate layout")
            return crate.extractfile(matches[0]).read().decode()
        meta = tomllib.loads(read("Cargo.toml"))["package"]
        vcs = json.loads(read(".cargo_vcs_info.json"))
        require(vcs["git"]["sha1"] == PIN["commit"], "source revision")
        require(meta["license"] == PIN["license"] and meta["version"] == PIN["version"],
                "license or version drift")
        name = meta["name"]
        require(name.endswith("-" + spec["suffix"]), "wrong dependency role")
        lock = read("Cargo.lock")
    # The registry archive records itself as a local root. Reclassify exactly
    # that node for the temporary consumer and retain its dependency pins.
    line = f'name = "{name}"\nversion = "{PIN["version"]}"\n'
    require(lock.count(line) == 1, "missing lock root")
    ident = 'source = "registry+https://github.com/rust-lang/crates.io-index"\n'
    return name, lock.replace(line, line + ident + f'checksum = "{spec["archive"]}"\n')


def cargo(work, *args, **env):
    command = ["cargo", "+" + PIN["toolchain"], *args]
    log = work / (args[0] + ".log")
    with log.open("wb") as output:
        result = subprocess.run(command, cwd=work, env=dict(os.environ, **env),
                                stdout=output, stderr=subprocess.STDOUT, timeout=360)
    if result.returncode:
        # Leave compiler diagnostics in the local build tree.
        for line in log.read_text(errors="replace").splitlines():
            if line.startswith("error["):
                print(line[:12])
        raise SystemExit(f"{work.name} {args[0]} failed, inspect {log.name}")


def stage(role, cache, *, apple=False):
    work = (APPLE_OUT if apple else OUT) / role
    mac_host = apple and role == "host"
    (work / "src").mkdir(parents=True, exist_ok=True)
    archives = cache
    if apple and cache is None and not os.environ.get("ORION_SOURCE_RECORD"):
        # Prefer the local registry after first use. artifact() still checks
        # the full archive digest, version, license and repository revision.
        home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
        matches = (home / "registry/cache").glob(
            f"index.crates.io-*/*-{PIN[role]['suffix']}-{PIN['version']}.crate")
        archives = next((p.parent for p in matches
                         if hashlib.sha256(p.read_bytes()).hexdigest() == PIN[role]["archive"]), None)
    name, _ = artifact(role, archives)
    alias = "sdk" if role == "guest" else "engine"
    source = (ROOT / "guests/flash-component/main.rs" if role == "guest"
              else ADAPTER / "qualification/main.rs")
    if mac_host:
        source = ADAPTER / "apple/main.rs"
    # Avoid relinking the development host and guest on every local call.
    def install(src, dst):
        if not apple or not dst.is_file() or dst.read_bytes() != src.read_bytes():
            shutil.copyfile(src, dst)
    install(source, work / "src/main.rs")
    if mac_host:
        install(ADAPTER / "qualification/local.rs", work / "src/local.rs")
    elif role == "host":
        for src in (ADAPTER / "qualification").glob("*.rs"):
            shutil.copyfile(src, work / "src" / src.name)
        for src in (ROOT / "services/orion-runner/src/flash").glob("*.rs"):
            shutil.copyfile(src, work / "src" / src.name)
        for src in (ROOT / "tests/performance/flash-activation").glob("*.rs"):
            shutil.copyfile(src, work / "src" / src.name)
    spec = PIN[role]
    feature = "hvf" if mac_host else spec["feature"]
    manifest = f"""[package]
name = "orion-flash-{role}"
version = "0.1.0"
edition = "2024"
publish = false
[workspace]
[dependencies]
{alias} = {{package="{name}",version="={PIN['version']}",default-features=false,features=["{feature}"]}}
"""
    if role == "host" and not apple:
        for package in ("orion-runtime-flash", "orion-runtime-api", "orion-domain",
                        "orion-errors", "orion-testkit", "orion-protocol"):
            path = json.dumps(str(ROOT / "crates" / package))
            manifest += f'{package} = {{ version = "=0.1.0-dev", path = {path} }}\n'
        manifest += 'getrandom = "=0.4.3"\nserde_json = "=1.0.157"\n'
        manifest += 'rustix = { version = "=1.1.7", features = ["net","process","time"] }\n'
    elif role == "guest":
        manifest += """wasmi = { version = "=2.0.6", default-features = false, features = ["stable","validate"] }

[profile.release]
opt-level = "z"
strip = "symbols"
codegen-units = 1
"""
    (work / "Cargo.toml").write_text(manifest)
    key = "apple-host" if mac_host else role
    seed = (ROOT / f"third_party/checksums/flash-{key}.lock.in").read_text()
    resolved = seed.replace("@SDK_PREFIX@", name.removesuffix("-" + spec["suffix"]))
    (work / "Cargo.lock").write_text(resolved)
    verify_lock(work)
    # Metadata resolution runs no dependency build scripts. Verify the entire
    # consumer lock before permitting a frozen compile.
    platform = TARGET if role == "guest" else "x86_64-unknown-linux-gnu"
    if apple:
        platform = ARM if role == "guest" else MAC
    cargo(work, "metadata", "--quiet", "--format-version=1", "--filter-platform", platform,
          "--locked",
          *(["--offline"] if cache else []))
    verify_lock(work)
    entries = tomllib.loads((work / "Cargo.lock").read_text())["package"]
    require(any(p["name"] == name and p.get("checksum") == spec["archive"] for p in entries),
            "missing verified root")
    print(f"PASS {role} archive, revision, license and {len(entries)} locked packages")


def verify_lock(work):
    role = work.name
    path = work / "Cargo.lock"
    file = "flash-apple.sha256" if work == APPLE_OUT / "host" else "flash.sha256"
    sums = (ROOT / "third_party/checksums" / file).read_text().splitlines()
    digest = hashlib.sha256(path.read_bytes()).hexdigest()
    require(f"{digest}  {role}/Cargo.lock" in sums, f"{role} dependency drift {digest}")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--cache", type=Path, help="offline crate archive directory")
    modes = parser.add_mutually_exclusive_group()
    modes.add_argument("--resolve-only", action="store_true")
    modes.add_argument("--build-only", action="store_true")
    args = parser.parse_args()
    if not args.build_only:
        for role in ("guest", "host"):
            stage(role, args.cache)
    if args.resolve_only:
        return
    guest, host = OUT / "guest", OUT / "host"
    for work in (guest, host):
        verify_lock(work)
    # Panic locations can embed the builder's absolute paths in the ELF.
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve()
    flags = (f"{RUSTFLAGS} --remap-path-prefix={home}=/cargo"
             f" --remap-path-prefix={guest}=/guest")
    cargo(guest, "build", "--frozen", "--release", "--target", TARGET,
          CARGO_TARGET_X86_64_UNKNOWN_NONE_RUSTFLAGS=flags)
    image = guest / "target" / TARGET / "release/orion-flash-guest"
    data = image.read_bytes()
    require(data[:4] == b"\x7fELF" and len(data) <= 1536 * 1024, "unexpected guest image")
    digest = hashlib.sha256(data).hexdigest()
    print("Guest SHA-256", digest)
    expected = (ROOT / "third_party/checksums/flash.sha256").read_text().splitlines()
    require(f"{digest}  guest/orion-flash-guest" in expected, "unexpected guest digest")
    cargo(host, "build", "--frozen", "--release", ORION_GUEST=str(image), ORION_SDK_VERSION=PIN["version"])
    print("PASS compiled pinned KVM adapter with embedded fixed guest")


if __name__ == "__main__":
    main()
