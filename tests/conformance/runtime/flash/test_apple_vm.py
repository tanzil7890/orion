"""Exercise the public module launcher after hardware verification on Apple Silicon."""
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import unittest

LAUNCHER = Path(__file__).with_name("apple.py")
# Binary Wasm with one function type, (i32, i32) -> i32, exported as run.
HEADER = bytes.fromhex("0061736d01000000 01070160027f7f017f")
FUNCTION = bytes.fromhex("03020100 0707010372756e00")
RUN = HEADER + FUNCTION + b"\x00"
DOUBLE_BODY = bytes.fromhex("0a09010700200041026c0b")
DOUBLE = RUN + DOUBLE_BODY
ADD = RUN + bytes.fromhex("0a09010700200020016a0b")
# Import m.f at index 0 and export the otherwise valid double function at 1.
IMPORT = HEADER + bytes.fromhex("020701016d01660000") + FUNCTION + b"\x01" + DOUBLE_BODY
# loop { br_if 0 (local.get 0) }; i32.const 42
LOOP = RUN + bytes.fromhex("0a0d010b00034020000d000b412a0b")


class AppleVM(unittest.TestCase):
    def invoke(self, module, argument, status=0):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "fixture.wasm"
            path.write_bytes(module)
            result = subprocess.run(
                [sys.executable, "-u", LAUNCHER, "run", "--", path, str(argument)],
                capture_output=True, text=True, timeout=120,
            )
        self.assertEqual(result.returncode, status, result.stderr)
        # codesign writes these informational lines to stderr even on success.
        errors = [line for line in result.stderr.splitlines() if not re.fullmatch(
            r"(?:.+/orion-flash-host: replacing existing signature|Executable=.+/orion-flash-host)",
            line)]
        if status == 0:
            self.assertEqual(errors, [])
            self.assertTrue(result.stdout, "Missing module result")
            return result.stdout.splitlines()[-1]
        self.assertNotRegex(result.stdout, r"(?m)^-?[0-9]+$")
        return errors

    def rejected_in_guest(self, module, argument):
        self.assertEqual(self.invoke(module, argument, 1),
                         ["Flash refused module rejected", "Flash host failed with exit 1"])

    def test_documented_double_and_repeat(self):
        for arg, expected in [(21, 42), (-7, -14), (0, 0), (21, 42)]:
            with self.subTest(arg=arg):
                self.assertEqual(self.invoke(DOUBLE, arg), str(expected))

    def test_new_vm_adds_zero_counter_across_signed_range(self):
        for arg in (-(2**31), -41, 2**31 - 1):
            with self.subTest(arg=arg):
                self.assertEqual(self.invoke(ADD, arg), str(arg))

    def test_launcher_rejects_invalid_arguments_and_oversized_input(self):
        for arg in (-(2**31) - 1, 2**31):
            self.assertEqual(self.invoke(DOUBLE, arg, 1), ["Argument must fit i32"])
        errors = self.invoke(DOUBLE, "invalid", 2)
        self.assertTrue(errors[0].startswith("usage: "))
        self.assertTrue(errors[-1].endswith("argument arg: invalid int value: 'invalid'"))
        self.assertEqual(self.invoke(bytes(2049), 0, 1),
                         ["Use a regular Wasm file of 8 to 2048 bytes"])

    def test_malformed_and_importing_modules(self):
        self.rejected_in_guest(bytes(8), 0)
        self.rejected_in_guest(IMPORT, 21)

    def test_fuel_bounds_an_otherwise_valid_loop(self):
        # The very same bytes terminate for zero and branch forever for one.
        # Only a guest rejection counts. A watchdog timeout or crash must fail.
        self.assertEqual(self.invoke(LOOP, 0), "42")
        self.rejected_in_guest(LOOP, 1)


if __name__ == "__main__":
    unittest.main()
