"""The production binary must have no path to the development backend."""
import subprocess

tree = subprocess.check_output(["cargo", "tree", "--locked", "-p", "orion-control", "-e", "normal"], text=True)
if "orion-runtime-fake" in tree:
    raise SystemExit("Development adapter in default control dependencies")
blocked=subprocess.run(["cargo","check","--locked","--release","-p","orion-control","--features","dev-fake"],
                       text=True,capture_output=True)
if blocked.returncode==0 or "Model runtime is unavailable in production builds" not in blocked.stderr:
    raise SystemExit("Missing or inconclusive production exclusion check")

for package in ["orion-domain", "orion-errors", "orion-state-machine", "orion-eventing", "orion-placement"]:
    direct = subprocess.check_output(["cargo","tree","--locked","-p",package,"--depth","1","--prefix","none","-e","normal"],text=True)
    allowed = {package,"serde","uuid","orion-domain","orion-errors"}
    if package == "orion-placement":
        allowed.add("orion-runtime-api")
    unexpected = {line.split()[0] for line in direct.splitlines()} - allowed
    if unexpected:
        raise SystemExit(f"Unexpected {package} dependencies {unexpected}")

for package in ["orion-control", "orion-node"]:
    tree = subprocess.check_output(
        ["cargo","tree","--locked","-p",package,"-e","normal"],text=True)
    for dependency in ("orion-image", "orion-builder", "orion-edge", "orion-runtime-flash", "orion-crypto", "orion-snapshot", "orion-cas", "orion-store", "orion-eventing", "orion-placement", "postgres v", "tokio-postgres v"):
        if dependency in tree:
            raise SystemExit(f"Development dependency {dependency} linked into {package}")

flash = subprocess.run(
    ["cargo", "check", "--locked", "--release", "-p", "orion-node", "--lib",
     "--features", "dev-flash"], text=True, capture_output=True)
if flash.returncode == 0 or "Flash qualification is unavailable in production builds" not in flash.stderr:
    raise SystemExit("Missing or inconclusive Flash production exclusion check")

for package in ("orion-control", "orion-node"):
    reconcile = subprocess.run(
        ["cargo", "check", "--locked", "--release", "-p", package, "--lib",
         "--features", "dev-reconcile"], text=True, capture_output=True)
    if (reconcile.returncode == 0 or
            "Activation qualification is unavailable in production builds" not in reconcile.stderr):
        raise SystemExit(f"Missing or inconclusive activation exclusion in {package}")

model = subprocess.run(
    ["cargo", "check", "--locked", "--release", "-p", "orion-control",
     "--features", "dev-postgres"], text=True, capture_output=True)
if model.returncode == 0 or "Model runtime is unavailable in production builds" not in model.stderr:
    raise SystemExit("Missing or inconclusive PostgreSQL model exclusion check")

edge = subprocess.run(
    ["cargo", "check", "--locked", "--release", "-p", "orion-edge", "--features", "dev-edge"],
    text=True, capture_output=True)
if edge.returncode == 0 or "Edge qualification is unavailable in production builds" not in edge.stderr:
    raise SystemExit("Missing or inconclusive edge production exclusion check")

tree = subprocess.check_output(
    ["cargo", "tree", "--locked", "-p", "orion-edge", "--features", "dev-edge", "-e", "normal"],
    text=True)
for forbidden in ("orion-control", "orion-store", "postgres v", "orion-node", "orion-runtime-flash",
                  "orion-runtime-fake", "orion-broker"):
    if forbidden in tree:
        raise SystemExit(f"Control or execution dependency {forbidden} linked into edge")

# These switches have distinct trust boundaries. Check each independently
# so another feature's compile error cannot appear to enforce this one.
for package, feature, expected in [
    ("orion-builder", "dev-builder", "Image qualification is unavailable in production builds"),
    ("orion-builder", "dev-publish", "Image qualification is unavailable in production builds"),
    ("orion-node", "dev-template", "Template admission is unavailable in production builds"),
    ("orion-edge", "dev-remote", "Edge qualification is unavailable in production builds"),
    ("orion-exec", "dev-replay", "Durable replay is unavailable in production builds"),
    ("orion-edge", "dev-replay", "Durable replay is unavailable in production builds"),
]:
    check = subprocess.run(
        ["cargo", "check", "--locked", "--release", "-p", package, "--features", feature],
        text=True, capture_output=True)
    if check.returncode == 0 or expected not in check.stderr:
        raise SystemExit(f"Missing or inconclusive production exclusion for {package}/{feature}")

for package, feature in [("orion-builder", "dev-publish"), ("orion-control", "dev-postgres"),
                         ("orion-node", "dev-template")]:
    tree = subprocess.check_output(
        ["cargo", "tree", "--locked", "-p", package, "--features", feature, "-e", "normal"],
        text=True)
    if "tar v" in tree or "flate2 v" in tree:
        raise SystemExit(f"Archive parser linked into {package}/{feature}")

# Exercise the actual default binaries as well as inspecting the Cargo graph.
# Never supply a routable target or credentials to a release refusal probe.
subprocess.run(["cargo", "build", "--locked", "--release", "-p", "orion-edge",
                "-p", "orion-control", "-p", "orion-builder"], check=True)
for binary, args, expected in [
    ("orion-builder", ["assemble"], "Orion Builder requires the isolated Linux development profile"),
    ("orion-control", ["serve"], "Usage: orion-control --version"),
    ("orion-edge", ["qualify"], "Orion Edge requires the isolated Linux development profile"),
    ("orion-edge", ["qualify-remote", "127.0.0.1:9443"],
     "Orion Edge requires the isolated Linux development profile"),
]:
    refused = subprocess.run([f"target/release/{binary}", *args], env={}, capture_output=True,
                             text=True, timeout=3)
    if refused.returncode == 0 or refused.stdout or refused.stderr.strip() != expected:
        raise SystemExit(f"Unqualified service mode in {binary}")
print("PASS release binaries refused local development and remote serving modes")
