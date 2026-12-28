"""The production binary must have no path to the development backend."""
import subprocess

tree = subprocess.check_output(["cargo", "tree", "--locked", "-p", "orion-control", "-e", "normal"], text=True)
if "orion-runtime-fake" in tree:
    raise SystemExit("Development adapter in default control dependencies")
