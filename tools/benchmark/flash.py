"""Compare trials within the same host class. Reject missing or corrupt rows."""
import json
from pathlib import Path
from statistics import median
import sys

# Qualification ceilings in microseconds. See docs/adr/0010-flash-qualification.md.
CEILINGS = {"clone_ns": (4000, 7000), "first_exec_ns": (1000, 2000),
            "rewind_ns": (1500, 3000), "terminate_ns": (13000, 18000),
            "terminate_cpu_ns": (1000, 2000)}


def budgets(kernel, virtualization):
    # Hosted jobs can use either cloud with the very same OS image.
    # Unknown combinations keep the tighter original elapsed-time limits.
    if kernel.endswith("-aws") and virtualization == "amazon":
        return {**CEILINGS, "terminate_ns": (18000, 21000)}
    return CEILINGS.copy()


def verify(rows, kernel="", virtualization=""):
    if [b["batch"] for b in rows] != [1, 2, 3] or any(b["n"] != 7000 for b in rows):
        raise ValueError("incomplete Flash sample")
    for stage, limits in budgets(kernel, virtualization).items():
        for row in rows:
            values = row[stage]
            if (len(values) != 3 or any(type(v) is not int or v <= 0 for v in values)
                    or sorted(values) != values):
                raise ValueError(f"invalid distribution for {stage}")
        for rank, cap in enumerate(limits, 1):
            measured = median(b[stage][rank] for b in rows)
            if measured > 1000 * cap:
                raise ValueError(f"{stage} p{[50, 95, 99][rank]} {measured} ns exceeds {cap} us")


if __name__ == "__main__":
    lines = Path(sys.argv[1]).read_text().splitlines()
    kernel, = [line.split()[1] for line in lines if line.startswith("Linux ")]
    platform, = [line.removeprefix("ORION_VIRT ") for line in lines if line.startswith("ORION_VIRT ")]
    print("Flash host", kernel, platform, "budgets (us)", budgets(kernel, platform))
    verify([json.loads(line.split(" ", 1)[1])
            for line in lines if line.startswith("ORION_BATCH ")], kernel, platform)
    print("PASS Flash latency budgets")
