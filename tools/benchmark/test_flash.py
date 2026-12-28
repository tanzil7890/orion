"""Check the gate even where KVM is unavailable."""
from copy import deepcopy
import unittest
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
