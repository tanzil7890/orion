"""Local safety and image tests. These tests never imply a VM boot."""
import contextlib
import io
import json
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch

import apple
import apple_benchmark
import build
from apple_image import check_elf, compiler_host


def fixture():
    image = bytearray(400)
    image[:6] = b"\x7fELF\x02\x01"
    struct.pack_into("<HH", image, 16, 3, 183)
    struct.pack_into("<QQQ", image, 24, 4096, 64, 176)
    struct.pack_into("<HHHH", image, 54, 56, 2, 64, 1)
    struct.pack_into("<II6Q", image, 64, 1, 5, 0, 4096, 0, 8, 16, 4096)
    struct.pack_into("<II6Q", image, 120, 1, 4, 8, 8192, 0, 8, 16, 4096)
    struct.pack_into("<II4QII2Q", image, 176, 0, 4, 0, 0, 240, 24, 0, 0, 8, 24)
    struct.pack_into("<QQq", image, 240, 8192, 1027, 0)
    return image


class AppleGuest(unittest.TestCase):
    def test_system_roots_only_for_unconfigured_mac_python(self):
        with patch.object(build.sys, "platform", "darwin"), patch.dict(os.environ, clear=True), \
                patch.object(build.ssl, "get_default_verify_paths") as paths, \
                patch.object(build.ssl, "create_default_context") as context:
            paths.return_value.cafile = paths.return_value.capath = None
            self.assertIs(build.registry_context(), context.return_value)
            context.assert_called_once_with(cafile="/etc/ssl/cert.pem")
            for key in ("SSL_CERT_FILE", "SSL_CERT_DIR"):
                with patch.dict(os.environ, {key: "/custom"}):
                    self.assertIsNone(build.registry_context())
            paths.return_value.cafile = "/configured"
            self.assertIsNone(build.registry_context())
            context.assert_called_once()

    def test_benchmark_rejects_incomplete_samples_and_uses_nearest_rank(self):
        row = [[1]*7, list(range(1, 101))]
        self.assertEqual(apple_benchmark.decode(json.dumps(row)), row)
        for bad in ([], [row[0], row[1][:-1]], [[True]*7, row[1]], [[0]*7, row[1]],
                    [[1]*8, row[1]], [[30_000_000_000]*7, row[1]]):
            with self.assertRaises(SystemExit):
                apple_benchmark.decode(json.dumps(bad))
        with self.assertRaises(SystemExit):
            apple_benchmark.decode(b"incomplete")
        self.assertEqual(apple_benchmark.summary(row[1][::-1]), (100, 1, 50.5, 50.5, 95, 99, 100))

    def test_benchmark_fails_closed_and_reaps_invalid_worker(self):
        with patch.object(apple_benchmark.sp, "Popen") as start:
            worker = start.return_value.__enter__.return_value
            worker.returncode = None
            worker.stdout.readline.side_effect = TimeoutError("deadline")
            with self.assertRaises(TimeoutError):
                apple_benchmark.sample("/host", "/tmp", {})
            worker.kill.assert_called_once()
            start.return_value.__exit__.assert_called_once()
        for count in ("0", "1001"):
            with patch.object(apple.sys, "argv", ["apple.py", "benchmark", count]):
                with self.assertRaisesRegex(SystemExit, "VM samples"):
                    apple.main()

    def test_only_arm_pie_and_relative_data_relocations(self):
        check_elf(fixture())
        for offset, value in [(0, 0), (16, 2), (18, 62), (24, 0), (32, 401),
                              (40, 401), (56, 0), (64, 3), (68, 7), (72, 395),
                              (136, 4096), (180, 9), (208, 25), (232, 8),
                              (240, 4096), (240, 8201), (248, 1026)]:
            with self.subTest(offset=offset, value=value):
                image = fixture()
                struct.pack_into("<H", image, offset, value)
                with self.assertRaises(SystemExit):
                    check_elf(image)

    def test_truncated_or_oversized(self):
        for image in (b"", fixture()[:50], fixture()[:100], fixture()[:263],
                      fixture() + bytes(1536 * 1024)):
            with self.assertRaises(SystemExit):
                check_elf(image)

    def test_entitlement_must_be_exact(self):
        key = "com.apple.security.hypervisor"
        apple.check_entitlements((apple.ADAPTER / "apple/entitlements.plist").read_bytes())
        for permissions in ({}, {key: 1}, {key: False}, {key: True, "extra": True}):
            with self.assertRaises(SystemExit):
                apple.check_entitlements(plistlib.dumps(permissions))

    def test_mismatched_signed_entitlements_abort_before_execution(self):
        def inspect(command, **options):
            self.assertTrue(options["check"])
            if "-d" in command:
                self.assertIn("--xml", command)
                dest = Path(command[command.index("--entitlements")+1])
                dest.write_bytes(plistlib.dumps({"unexpected": True}))

        with patch.object(apple, "cargo"), patch.object(apple, "verify_lock"), \
                patch.object(apple.sp, "run", side_effect=inspect):
            with self.assertRaisesRegex(SystemExit, "Unexpected entitlements"):
                apple.build_host(Path("/image"))

    def test_rejects_links_pipes_and_bad_lengths(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "module.wasm"
            for size in (8, 2048):
                source.write_bytes(bytes(size))
                self.assertEqual(apple.module_bytes(source), bytes(size))
            link = source.with_suffix(".link")
            link.symlink_to(source)
            with self.assertRaises(OSError):
                apple.module_bytes(link)
            for size in (0, 7, 2049):
                source.write_bytes(bytes(size))
                with self.assertRaises(SystemExit):
                    apple.module_bytes(source)
            fifo = source.with_suffix(".fifo")
            os.mkfifo(fifo)
            with self.assertRaises(SystemExit):
                apple.module_bytes(fifo)

    def test_run_fails_before_build_without_hardware(self):
        for mode in (["verify"], ["run", "any.wasm", "9"], ["benchmark"]):
            with patch.object(apple.sys, "argv", ["apple.py", *mode]), \
                    patch.object(apple, "native", return_value=False), \
                    patch.object(apple, "stage") as stage:
                with self.assertRaisesRegex(SystemExit, "No hardware"):
                    apple.main()
                stage.assert_not_called()

    def test_platform_and_hardware_probe(self):
        with patch.object(apple.sys, "platform", "darwin"), \
                patch.object(apple.os, "geteuid", return_value=501) as uid, \
                patch.object(apple.platform, "machine", return_value="arm64") as arch, \
                patch.object(apple.sp, "check_output") as probe:
            probe.return_value = b"1\n"
            self.assertTrue(apple.native())
            probe.return_value = b"0\n"
            self.assertFalse(apple.native())
            probe.return_value = b"2\n"
            with self.assertRaises(SystemExit):
                apple.native()
            uid.return_value = 0
            with self.assertRaises(SystemExit):
                apple.native()
            uid.return_value = 501
            arch.return_value = "x86_64"
            with self.assertRaises(SystemExit):
                apple.native()

    def test_compiler_host_must_match_native_platform(self):
        with patch.object(apple.sys, "platform", "darwin"), \
                patch.object(apple.sp, "check_output") as probe:
            probe.return_value = "host: x86_64-unknown-linux-gnu\nrelease: 1.95.0\n"
            with self.assertRaises(SystemExit):
                compiler_host()
            probe.return_value = "host: aarch64-apple-darwin\nrelease: 1.95.0\n"
            self.assertEqual(compiler_host(), apple.MAC)
            probe.return_value = "host: aarch64-apple-darwin\nrelease: 1.93.1\n"
            with self.assertRaises(SystemExit):
                compiler_host()

    def test_launch_preserves_only_bounded_integer_results(self):
        with patch.object(apple.resource, "setrlimit"), patch.object(apple.sp, "run") as run:
            run.return_value = subprocess.CompletedProcess([], 0, b"-41\n", b"")
            host = Path("/host")
            self.assertEqual(apple.launch(host, arg=-41, data=b"12345678"), b"-41\n")
            self.assertEqual(run.call_args.args[0], ["/host", "run", "-41"])
            self.assertEqual(run.call_args.kwargs["input"], b"12345678")
            for invalid in (b"", b"2147483648\n", b"hello\n", b"1\n2\n"):
                run.return_value = subprocess.CompletedProcess([], 0, invalid, b"")
                with self.assertRaises(SystemExit):
                    apple.launch(host, arg=0)
            with self.assertRaises(SystemExit):
                apple.launch(host)
            run.side_effect = subprocess.TimeoutExpired("/host", 30)
            with self.assertRaises(subprocess.TimeoutExpired):
                apple.launch(host)

    def test_refusal_requires_exact_exit_and_diagnostic(self):
        with patch.object(apple.resource, "setrlimit"), patch.object(apple.sp, "run") as run, \
                contextlib.redirect_stdout(io.StringIO()):
            run.return_value = subprocess.CompletedProcess([], 3, b"", apple.DENIAL)
            apple.launch(Path("/host"), denied=True)
            self.assertEqual(run.call_args.kwargs["timeout"], 30)
            self.assertEqual(set(run.call_args.kwargs["env"]), {"PATH", "TMPDIR"})
            for code, output, error in ((0, b"", b""), (3, b"ok", apple.DENIAL), (3, b"", b"")):
                run.return_value = subprocess.CompletedProcess([], code, output, error)
                with self.assertRaises(SystemExit):
                    apple.launch(Path("/host"), denied=True)


if __name__ == "__main__":
    unittest.main()
