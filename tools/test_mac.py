"""Exercise Mac setup policy without installing tools or requiring macOS."""
import hashlib
import io
from pathlib import Path
import subprocess
import tarfile
import tempfile
import unittest
from unittest.mock import patch

import mac


class Setup(unittest.TestCase):
    def test_native_network_libraries_stay_on_linux(self):
        for target in (mac.HOST, "x86_64-unknown-linux-gnu"):
            tree = subprocess.check_output(
                ["cargo", "tree", "--locked", "-p", "orion-net-broker", "--target", target,
                 "--edges", "normal", "--prefix", "none"], cwd=mac.ROOT, text=True)
            packages = {line.split()[0] for line in tree.splitlines()}
            for package in ("curl", "curl-sys", "openssl-sys"):
                self.assertEqual(package in packages, target != mac.HOST)

    def test_non_native_tool_is_never_run(self):
        with patch.object(mac.sp, "run", return_value=subprocess.CompletedProcess(
                [], 0, "x86_64", "")), patch.object(mac, "output") as version:
            self.assertFalse(mac.matches("/tool", "1.0"))
            version.assert_not_called()

    def test_install_validates_before_publishing(self):
        data = io.BytesIO()
        with tarfile.open(fileobj=data, mode="w:gz") as archive:
            entry = tarfile.TarInfo("bin/tool")
            entry.size = 3
            archive.addfile(entry, io.BytesIO(b"bin"))
        release = data.getvalue()

        def download(command, check):
            self.assertTrue(check)
            Path(command[command.index("-o") + 1]).write_bytes(release)

        with tempfile.TemporaryDirectory() as tmp, patch.object(mac, "BIN", Path(tmp).resolve()), \
                patch.object(mac.sp, "run", side_effect=download) as curl, \
                patch.object(mac, "matches", return_value=True) as verify:
            path = mac.BIN / "tool"
            with patch.dict(mac.TOOLS, tool=("1.0", "asset", "invalid", "bin/tool")):
                with self.assertRaisesRegex(SystemExit, "checksum"):
                    mac.install("tool")
                verify.assert_not_called()
                self.assertFalse(path.exists())
            digest = hashlib.sha256(release).hexdigest()
            with patch.dict(mac.TOOLS, tool=("1.0", "asset", digest, "bin/tool")):
                mac.install("tool")
                self.assertEqual(path.read_bytes(), b"bin")
                path.write_bytes(b"unrelated")
                with self.assertRaisesRegex(SystemExit, "Refusing"):
                    mac.install("tool")
                self.assertEqual(path.read_bytes(), b"unrelated")
                self.assertEqual(curl.call_count, 2)

    def test_doctor_never_installs_and_setup_reuses_components(self):
        with patch.object(mac, "output", return_value="no installed toolchains") as output, \
                patch.object(mac.sp, "run") as run:
            with self.assertRaisesRegex(SystemExit, "Missing"):
                mac.toolchain("1.95.0", [], mac.GUEST, False)
            installed = "\n".join(f"{name}-{mac.HOST}" for name in ("rustc", "cargo", "rust-std"))
            host = f"host: {mac.HOST}\nrelease: 1.95.0"
            output.side_effect = [f"1.95.0-{mac.HOST}", installed + f"\nrust-std-{mac.GUEST}", host, host]
            mac.toolchain("1.95.0", [], mac.GUEST, True)
            run.assert_not_called()


if __name__ == "__main__":
    unittest.main()
