"""Shared command-line cases: the Python parser must agree with protocol/line-cases.json.

The Rust core runs the same file (clients/core/tests/line_cases.rs). Cases marked
with "drift" are known disagreements between the two parsers and are skipped on
both sides until one side is fixed. Cases with "scope": "brain" are lines the brain consumes itself
(`ink` is rewritten to a draw line, `suspicious` is never sent); the Rust test skips them.
"""

import json
from pathlib import Path

import pytest

from opendive.commands import Command, parse_all

CASES = json.loads((Path(__file__).resolve().parents[1] / "protocol" / "line-cases.json").read_text(encoding="utf-8"))
LIVE = [c for c in CASES if "drift" not in c]


class _Elements:
    """Any element id resolves, so element lines are judged on their syntax."""

    table = None

    def get(self, n):
        return {"title": "Save", "role": "button"}


def _accepted(line: str) -> bool:
    parsed = parse_all(line, elements=_Elements())
    return len(parsed) == 1 and isinstance(parsed[0], Command)


def test_case_file_is_well_formed():
    assert len(CASES) >= 60
    for case in CASES:
        assert isinstance(case["line"], str)
        assert isinstance(case["ok"], bool)


@pytest.mark.parametrize("case", LIVE, ids=[repr(c["line"]) for c in LIVE])
def test_python_parser_matches_case(case):
    assert _accepted(case["line"]) is case["ok"], case["line"]
