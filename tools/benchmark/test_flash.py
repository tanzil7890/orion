"""Check the gate even where KVM is unavailable."""
from copy import deepcopy
import unittest
import json
from pathlib import Path
from flash import CEILINGS, verify


def sample():
    return [dict(batch=batch, n=7000, **{
        key: [1, p95 * 1000, p99 * 1000] for key, (p95, p99) in CEILINGS.items()
    }) for batch in (1, 2, 3)]


class Budget(unittest.TestCase):
    def test_noise_and_regression(self):
        for key in CEILINGS:
            for rank in (1, 2):
                with self.subTest(stage=key, rank=rank):
                    rows = sample()
                    rows[0][key][rank] += 1
                    verify(rows)
                    rows[1][key][rank] += 1
                    with self.assertRaises(ValueError):
                        verify(rows)

    def test_hardware_records_and_default_policy(self):
        folder = Path(__file__).resolve().parents[2] / "docs/benchmarks"
        azure = json.loads((folder / "flash-results.json").read_text())
        other = json.loads((folder / "flash-aws-calibration.json").read_text())
        verify(azure["batches"], "7.0.0-1024-azure", "microsoft")
        for kernel, virt in [("", ""), ("linux-aws", "microsoft"), ("linux-azure", "amazon")]:
            with self.assertRaisesRegex(ValueError, "terminate_ns p95"):
                verify(other["batches"], kernel, virt)
        verify(other["batches"], other["kernel"], other["virtualization"])
        for stage, p95 in [("terminate_cpu_ns", 1000001), ("terminate_ns", 18000001)]:
            rows = deepcopy(other["batches"])
            for row in rows:
                row[stage][1:] = [p95, p95]
            with self.assertRaisesRegex(ValueError, stage+" p95"):
                verify(rows, other["kernel"], other["virtualization"])

    def test_corrupt_and_incomplete(self):
        rows = sample()
        for broken in [rows[:-1], rows[::-1], rows + rows, []]:
            with self.assertRaises(ValueError):
                verify(broken)
        for patch in [dict(n=6999), dict(rewind_ns=[]), dict(clone_ns=[1, 3, 2]),
                      dict(terminate_ns=[0, 1, 2])]:
            broken = deepcopy(rows)
            broken[0].update(patch)
            with self.assertRaises(ValueError):
                verify(broken)


if __name__ == "__main__":
    unittest.main()
