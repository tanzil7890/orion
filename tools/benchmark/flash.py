"""Use three batches so one noisy shared-host scheduling burst cannot fail CI."""
import json
from pathlib import Path
from statistics import median
import sys

# Qualification ceilings in microseconds. See docs/benchmarks/flash-baseline.md.
CEILINGS = {"clone_ns": (4000, 7000), "first_exec_ns": (1000, 2000),
            "rewind_ns": (1500, 3000), "terminate_ns": (13000, 18000)}


def verify(rows):
    if [b["batch"] for b in rows] != [1, 2, 3] or any(b["n"] != 7000 for b in rows):
        raise ValueError("incomplete Flash sample")
    for stage, limits in CEILINGS.items():
        for row in rows:
            values = row[stage]
            if len(values) != 3 or sorted(values) != values or min(values) <= 0:
                raise ValueError(f"invalid distribution for {stage}")
        for rank, cap in enumerate(limits, 1):
            if median(b[stage][rank] for b in rows) > 1000 * cap:
                raise ValueError(f"{stage} exceeds p{[50, 95, 99][rank]} budget")
    print("PASS Flash latency budgets")


if __name__ == "__main__":
    verify([json.loads(line.split(" ", 1)[1])
            for line in Path(sys.argv[1]).read_text().splitlines()
            if line.startswith("ORION_BATCH ")])
