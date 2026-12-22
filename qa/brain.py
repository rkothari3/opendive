"""The brain as the harness starts it: `python qa/brain.py opendive serve ...`.

The product's brain, plus, for test runs, one extra rule: replacing a file asks, and the
headless client declines.
"""

from __future__ import annotations

import importlib
import re
import sys

REPLACES = re.compile(r"\b(replace|overwrite|overwritten|already exists|confirm save as)\b", re.IGNORECASE)


def harden(package: str):
    gate = importlib.import_module(f"{package}.safety.gate")
    original = gate.risky
    gate.risky = lambda text: original(text) or bool(REPLACES.search(text or ""))
    return gate


if __name__ == "__main__":
    package = sys.argv.pop(1)
    sys.path.pop(0)
    harden(package)
    sys.exit(importlib.import_module(f"{package}.cli").main())
