"""Fifth review of the safety gate (on #73 at fc0c6633), each
reproduced with the fake planner and a fake decider scoring every action
low. No real model is called.

1. A typed backtab (U+0019) or Escape (U+001B) did not drop the planned
   focus: only a Tab did.
2. A line that never ran (refused in Background, skipped by the repeat
   guard) still set the planned focus.
3. Background refused the move back and release that let go of the mouse
   when the run ended after a turn with a refused global shortcut.
4. Windows Document and Linux terminal elements came in as "field", a text
   field that keeps focus (Rust: uia.rs and atspi.rs tests).
Plus "Pagó" (paid) no longer reads as "pago" (payment).
"""

import asyncio

import pytest

from opendive.brain.loop import ActionTiming
from opendive.commands import parse_line
from opendive.decide.local import risky
from opendive.elements import parse_table

from test_brain import make
from test_elements import payload
from test_gate_round3 import DELETE, REPORT, SEARCH, el, run

pytestmark = pytest.mark.usefixtures("logged_confirm_text")

UNKNOWN = "(the focused element is unknown)"
BACKTAB, ESCAPE = "\x19", "\x1b"


@pytest.mark.parametrize("ch", [BACKTAB, ESCAPE, "\x08"])
def test_a_typed_backtab_or_escape_then_space_asks(monkeypatch, ch):
    ran, asked = run(monkeypatch, [SEARCH, DELETE], [f'type #3 "Jev"\ntype "{ch}"\npress space\ndone "x"\n'])
    assert asked == [f"press space {UNKNOWN}"], asked
    assert "press space" not in ran


@pytest.mark.parametrize("ch", [BACKTAB, ESCAPE])
def test_backtab_or_escape_then_a_space_in_the_same_text_asks(monkeypatch, ch):
    line = f'type #3 "Jev{ch} Bob"'
    ran, asked = run(monkeypatch, [SEARCH, DELETE], [f'{line}\ndone "x"\n'])
    assert asked == [f"{line} {UNKNOWN}"], asked


def test_a_line_break_still_keeps_the_typed_field(monkeypatch):
    ran, asked = run(monkeypatch, [SEARCH], ['type #3 "Jev"\npress return\ndone "x"\n'])
    assert asked == [] and "press return" in ran


@pytest.mark.parametrize("platform, shortcut", [("macos", "cmd+space"), ("windows", "win+r")])
def test_a_refused_turn_does_not_leave_its_planned_focus(monkeypatch, platform, shortcut):
    turns = ['type #3 "Jev"\npress tab\n', f'press {shortcut}\ntype #3 "x"\n', 'press return\ndone "x"\n']
    ran, asked = run(monkeypatch, [SEARCH, DELETE], turns, step_done=0.0, delay_s=0.05, platform=platform)
    assert 'type #3 "x"' not in ran
    assert asked == [f"press return {UNKNOWN}"], asked
    assert "press return" not in ran


def test_a_repeat_skipped_line_does_not_leave_its_planned_focus():
    brain, _, backend, _ = make('done "x"\n', platform="macos")
    brain.table = parse_table(payload(SEARCH))
    line = parse_line('type #3 "x"', elements=brain.table)
    brain._plan(line)
    assert brain._focus["role"] == "AXSearchField"
    brain._repeat_streak, brain._prev_actions = 1, [line.as_written]
    frame = brain.ring.newest()
    t = ActionTiming(1, 1, line.raw, frame.t, frame.t, frame.t, frame.t, frame.t)
    asyncio.run(brain._dispatch(line, t, frame))
    assert t.extra["verdict"] == "deny" and backend.posted == []
    assert brain._focus is None


def test_a_refused_shortcut_in_the_last_turn_does_not_block_the_let_go(monkeypatch):
    turns = ["move 10 72\nhold mouse\nmove 70 74\n", "press cmd+space\n"]
    ran, asked = run(monkeypatch, [REPORT, DELETE], turns, step_done=0.0)
    assert ran[:3] == ["move 10 72", "hold mouse", "move 70 74"]
    assert "press cmd+space" not in ran
    assert ran[3:] == ["move 10 72", "release mouse"], ran


@pytest.mark.parametrize("role", ["document", "terminal"])
def test_a_click_on_a_document_or_terminal_leaves_the_focus_unknown(monkeypatch, role):
    page = el(3, role, "Page", 2, 50, w=60)
    ran, asked = run(monkeypatch, [page], ['click 10 54\npress return\ndone "x"\n'])
    assert asked == [f"press return {UNKNOWN}"], asked


@pytest.mark.parametrize("text", ["Pagó", "PAGÓ", "Ya se pagó"])
def test_pago_past_tense_does_not_match(text):
    assert not risky(text), text


@pytest.mark.parametrize("text", ["Pago", "Pagar ahora", "Pagó y pagar", "Délete"])
def test_pay_words_and_marked_risk_words_still_match(text):
    assert risky(text), text
