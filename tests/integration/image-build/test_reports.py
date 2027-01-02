"""Portable evidence parser tests. They never start a VM or publish reports."""
from hashlib import sha256
import json
from pathlib import Path
import runpy
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

r = runpy.run_path(str(Path(__file__).with_name("reports.py")))


def example(role):
    return f"""
version = 4
[[package]]
name = "orion-flash-{role}"
version = "0.1.0"
dependencies = ["fixture 1.0.0", "fixture 2.0.0+build"]
[[package]]
name = "fixture"
version = "2.0.0+build"
source = "{r['REGISTRY']}"
checksum = "{sha256(b'package two').hexdigest()}"
[[package]]
name = "fixture"
version = "1.0.0"
source = "{r['REGISTRY']}"
checksum = "{sha256(b'package one').hexdigest()}"
""".encode()


class Reports(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.work = self.root / "target/flash"
        self.locks = {role + "/Cargo.lock": example(role) for role in r["TARGETS"]}

    def test_inventory_is_deterministic_and_resolves_versioned_edges_per_role(self):
        first = r["inventory"](self.locks)
        second = r["inventory"](dict(reversed(self.locks.items())))
        self.assertEqual(r["canonical"](first), r["canonical"](second))
        self.assertEqual((first["bomFormat"], first["specVersion"]), ("CycloneDX", "1.6"))
        components = {c["bom-ref"]: c for c in first["components"]}
        self.assertEqual(len(components), 6)
        for role in r["TARGETS"]:
            edge = next(d for d in first["dependencies"] if d["ref"] == f"{role}:orion-flash-{role}@0.1.0")
            self.assertEqual(edge["dependsOn"], [f"{role}:fixture@1.0.0", f"{role}:fixture@2.0.0+build"])
            package = components[edge["dependsOn"][1]]
            self.assertEqual(package["purl"], "pkg:cargo/fixture@2.0.0%2Bbuild")
            self.assertEqual(package["hashes"], [{"alg": "SHA-256", "content": sha256(b"package two").hexdigest()}])

    def test_unknown_source_checksum_ambiguity_and_orphans_fail_closed(self):
        for before, after in [
            (r["REGISTRY"].encode(), b"git+https://example.invalid"),
            (sha256(b"package two").hexdigest().encode(), b"bad"),
            (b"fixture 1.0.0", b"fixture"),
            (b"fixture 1.0.0", b"missing"),
            (b'orion-flash-host', b'other'),
        ]:
            with self.subTest(before=before), self.assertRaises(ValueError):
                r["inventory"]({**self.locks, "host/Cargo.lock": example("host").replace(before, after)})

    def test_advisory_summary_is_complete_and_does_not_copy_diagnostics(self):
        checks = {name: dict(errors=0, warnings=0) for name in ("advisories", "bans", "licenses", "sources")}
        checks["bans"]["warnings"] = 2

        def encode(stats):
            return json.dumps(dict(type="summary", fields=stats))

        diagnostic = json.dumps(dict(type="diagnostic", fields={"message": "/private/build/file"}))
        valid = encode(checks)
        parse = lambda data: r["audit_summary"](data, self.locks["guest/Cargo.lock"], r["TARGETS"]["guest"])
        result = parse(diagnostic + "\n" + valid)
        self.assertEqual((result["advisory_warnings"], result["warnings"]), (0, 2))
        self.assertNotIn("/private", json.dumps(result))
        for bad in ["", diagnostic, valid + "\n" + valid, encode({}),
                    encode(dict(checks, advisories=dict(errors=0, warnings=1))),
                    encode(dict(checks, licenses=dict(errors=1, warnings=0))),
                    encode(dict(checks, sources=dict(errors=False, warnings=0)))]:
            with self.subTest(record=bad), self.assertRaises(ValueError):
                parse(bad)

    def test_scanner_failure_is_fatal(self):
        (self.root / "deny.toml").write_text("[advisories]\n")
        version = subprocess.CompletedProcess([], 0, b"cargo-deny 0.22.3\n")
        with patch.object(subprocess, "run", side_effect=[version, subprocess.CalledProcessError(1, [])]) as run:
            with self.assertRaises(subprocess.CalledProcessError):
                r["audit"](self.root, self.work, self.locks, "1.95.0")
            command = run.call_args.args[0]
            self.assertIn("--locked", command)
            self.assertIn("--target", command)
            self.assertTrue(run.call_args.kwargs["check"])

    def test_metadata_is_bounded_and_cannot_follow_symlinks(self):
        target = self.root / "evidence"
        target.write_bytes(b"inert")
        link = self.root / "link"
        link.symlink_to(target)
        with self.assertRaises(ValueError):
            r["read"](link)
        with self.assertRaises(ValueError):
            r["read"](target, 4)
        with self.assertRaises(ValueError):
            r["canonical"]({"data": "x" * r["LIMIT"]})
        self.assertEqual(r["canonical"]({"z": 0, "a": True}), b'{"a":true,"z":0}')

    def test_staged_lock_and_component_bytes_must_match_reviewed_pins(self):
        inputs = {**self.locks, "guest/orion-flash-guest": b"inert"}
        pins = self.root / "third_party/checksums/flash.sha256"
        pins.parent.mkdir(parents=True)
        pins.write_text("".join(f"{sha256(data).hexdigest()}  {name}\n" for name, data in inputs.items()))
        for name, data in inputs.items():
            path = self.work / (name if name.endswith(".lock") else r["GUEST"])
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(data)
        self.assertEqual(r["pinned"](self.root, self.work), inputs)
        for key in [*self.locks, r["GUEST"]]:
            path = self.work / key
            saved = path.read_bytes()
            path.write_bytes(saved + b"x")
            with self.assertRaises(ValueError):
                r["pinned"](self.root, self.work)
            path.write_bytes(saved)

    def test_missing_repeated_or_unbound_evidence_rejected(self):
        self.work.mkdir(parents=True)
        guest, snapshot = r["digest"](b"guest"), r["digest"](b"snapshot")
        first = r["HERMETIC"] + guest[7:] + "\n"
        second = r["WARM"] + snapshot[7:] + "\n"
        for one, two in [("", second), (first, ""), (first + first, second),
                         (first, second + second), (first, second.replace(snapshot[7:], guest[7:])),
                         (first.replace(guest[7:], snapshot[7:]), second)]:
            (self.work / "hermetic.log").write_text(one)
            (self.work / "warm.log").write_text(two)
            with self.assertRaises(ValueError):
                r["compatibility"](self.work, guest, snapshot)


if __name__ == "__main__":
    unittest.main()
