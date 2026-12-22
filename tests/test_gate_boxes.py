"""What the code rules say about Return in a message box and rows typed into Excel, whatever the decider scores."""

import asyncio

import pytest

from opendive.commands import parse_line
from opendive.decide.fake import FakeDecider
from opendive.safety.gate import SafetyGate

from brain_host import as_brain_host


def verdict(monkeypatch, line, app=None, **el):
    as_brain_host(monkeypatch, "windows")
    gate = SafetyGate(FakeDecider({"risk": 0}), platform="windows")
    return asyncio.run(gate.assess(parse_line(line), targets=[el], app=app)).action


@pytest.mark.parametrize(
    ("title", "action"),
    [("Message #general", "confirm"), ("Reply", "confirm"), ("Message Body", "allow"), ("Search", "allow")],
)
def test_return_in_a_message_box_asks_at_a_low_score(monkeypatch, title, action):
    assert verdict(monkeypatch, "press return", role="field", title=title) == action


@pytest.mark.parametrize(
    ("el", "action"),
    [
        (dict(role="group", title="Book1 - Excel"), "allow"),
        (dict(role="cell", title="A1"), "allow"),
        (dict(role="field", title="File name"), "confirm"),
        (dict(role="group", title="Who's using Chrome?"), "confirm"),
    ],
)
def test_rows_go_into_the_sheet_but_not_into_a_box(monkeypatch, el, action):
    assert verdict(monkeypatch, 'type "a\\tb\\nc\\td\\n"', app="Excel", **el) == action
