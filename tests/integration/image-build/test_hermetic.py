"""Portable checks of the hermetic builder's allowlist and archive identity."""
from hashlib import sha256
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
import unittest

h = runpy.run_path(str(Path(__file__).with_name("hermetic.py")))


class Registry(unittest.TestCase):
    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.source = Path(tmp.name) / "input"
        self.dest = Path(tmp.name) / "private"
        index = Path("index") / h["SPARSE"]
        self.archive = Path("cache") / h["SPARSE"] / "demo-1.0.0.crate"
        self.allowed = {index / "config.json", index / ".cache/de/mo/demo", self.archive}
        for path in self.allowed | {Path("credentials.toml"), Path("src/demo/Cargo.toml")}:
            target = self.source / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(b"fixture")
        self.package = dict(name="demo", version="1.0.0", source=h["SOURCE"],
                            checksum=sha256(b"fixture").hexdigest())

    def stage(self, **update):
        h["registry"](self.source, self.dest, [dict(self.package, **update)])

    def test_only_allowlisted_files(self):
        self.stage()
        self.assertEqual({p.relative_to(self.dest) for p in self.dest.rglob("*") if p.is_file()},
                         self.allowed)

    def test_reject_mutable_or_redirection(self):
        for fields in (dict(checksum=""), dict(checksum="a"*64), dict(name="../demo"),
                       dict(version="1.0.0/../../else"), dict(source="git+https://example.invalid")):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                self.stage(**fields)
        path = self.source / self.archive
        path.unlink()
        path.symlink_to(self.source / "credentials.toml")
        with self.assertRaises(ValueError):
            self.stage()

    def test_short_index_paths(self):
        self.assertEqual([str(h["index_path"](name)) for name in ("a", "ab", "abc")],
                         ["1/a", "2/ab", "3/a/abc"])


if __name__ == "__main__":
    unittest.main()
