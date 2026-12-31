"""Keep progress synchronized without conflating the two source filenames."""
from pathlib import Path

def progress(name):
    text = Path(name).read_text()
    return tuple(text.split(start, 1)[1].split(end, 1)[0] for start, end in (
        ("## Current implementation","## 0."),
        ("## 22.1 Supported modes", "## 22.2 Bootstrap behavior"),
        ("## Milestone 2 —", "## Milestone 7 —"),
        ("# 32. First Pull Requests","# 33."),
        ("## 37.9 Implementation status","\0")
    ))

if progress("ORION_BRANDED_IMPLEMENTATION_PLAN.md") != progress("ORION_GREENFIELD_IMPLEMENTATION_PLAN.md"):
    raise SystemExit("Handbook implementation records differ")
