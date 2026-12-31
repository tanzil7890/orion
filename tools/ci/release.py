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
    for dependency in ("orion-runtime-flash", "orion-crypto", "orion-snapshot", "orion-cas", "orion-store", "orion-eventing", "orion-placement", "postgres v", "tokio-postgres v"):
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
