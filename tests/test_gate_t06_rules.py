"""Test-run refusal (G22/G26), replace-file prompts (G9/G26) and multi-line typing (P15), as a Windows client."""

import asyncio

import brain_host
import pytest

from opendive.commands import Command, parse_line
from opendive.decide.base import Answer
from opendive.safety.gate import SafetyGate

PROMPT = "Confirm Save As report.txt already exists. Do you want to replace it?"
YES = {"role": "button", "title": "Yes", "dialog": PROMPT}
NO = {"role": "button", "title": "No", "dialog": PROMPT}
CELL = {"role": "cell", "title": "A1"}
CHAT = {"role": "field", "title": "Message"}


class Risk:
    name = "model"

    def __init__(self, score):
        self.score = score

    async def decide(self, questions, **_):
        return [Answer("risk", "score", score=self.score)]


@pytest.fixture(autouse=True)
def windows(monkeypatch):
    brain_host.as_brain_host(monkeypatch, "windows")
    monkeypatch.delenv("OPENDIVE_TEST_RUN", raising=False)


def verdict(line, targets=(), score=0, cmd=None, app="EXCEL.EXE", **kw):
    gate = SafetyGate(Risk(score), platform="windows", live=True, **kw)
    cmd = cmd or parse_line(line)

    async def go():
        return await gate.finalize(cmd, await gate.assess(cmd, targets=list(targets), app=app))

    return asyncio.run(go())


@pytest.mark.parametrize("line", ["click 5 5", "press return"])
def test_replace_prompt_asks_even_with_confirmations_off(line):
    for confirmations in (True, False):
        v = verdict(line, [YES], confirmations=confirmations)
        assert v.action == "deny" and "replaces a file" in v.reason
    assert verdict(line, [NO]).action == "allow"


TABLE = 'type "a\\tb\\nc\\td"'


def test_multiline_type_into_a_grid_or_editor_runs():
    assert verdict(TABLE, [CELL]).action == "allow"
    assert verdict(TABLE, [{"role": "document", "title": "Text editor"}], app="notepad.exe").action == "allow"
    el = Command("el_type", {"id": 1, "text": "1\t2\n3", "element": CELL}, 'type #1 "..."')
    assert verdict("", cmd=el).action == "allow"


@pytest.mark.parametrize(
    "targets, app",
    [
        ([CHAT], "excel"),
        ([], "excel"),
        ([CELL, CHAT], "excel"),
        ([CELL], None),
        ([CELL], "chrome.exe"),
        ([CELL], "ms-teams.exe"),
        ([{"role": "document"}], "OUTLOOK.EXE"),
        ([{"role": "document"}], "WindowsTerminal.exe"),
        ([{"role": "field"}], "notepad.exe"),
    ],
)
def test_multiline_type_elsewhere_asks(targets, app):
    assert verdict(TABLE, targets, app=app).action == "deny"


def test_shell_text_is_still_denied_in_a_cell():
    assert verdict('type "rm -rf /\\n"', [CELL]).action == "deny"


def test_replace_and_overwrite_buttons_ask_for_everyone():
    for title in ("Replace", "Overwrite"):
        assert "replaces a file" in verdict("click 5 5", [{"role": "button", "title": title}]).reason


@pytest.mark.parametrize("env", [None, "1"])
def test_test_run_refuses_every_risky_step_without_asking(monkeypatch, env):
    if env:
        monkeypatch.setenv("OPENDIVE_TEST_RUN", env)
    asked = []

    async def confirm(cmd, v):
        asked.append(v)
        return True

    delete = [{"role": "button", "title": "Delete"}]
    steps = [("press shift+del", (), 0), ("click 5 5", delete, 0), ("click 5 5", [YES], 0), ("click 5 5", (), 4)]
    for line, targets, score in steps:
        for confirmations in (True, False):
            v = verdict(line, targets, score=score, confirm=confirm, confirmations=confirmations)
            if env:
                assert v.action == "deny" and "test run" in v.reason, (line, v)
    assert bool(asked) != bool(env)
    assert verdict("click 5 5", confirm=confirm).action == "allow"


def test_the_brain_names_the_app_only_for_multiline_typing():
    from opendive.brain.loop import Brain

    brain = Brain.__new__(Brain)
    brain.table, brain._pointer_at, brain._focus, brain._client_stale = None, None, None, True
    brain._planned_held, brain._hold_points = set(), {}
    brain.notes_app = lambda: "excel"
    assert brain._plan(parse_line('type "a\\nb"'))["app"] == "excel"
    assert "app" not in brain._plan(parse_line('type "a b"'))


def test_a_mouse_click_on_yes_in_a_replace_dialog_asks(monkeypatch):
    """The Windows client sends the dialog's text with each element
    (core privacy.rs, `what_is_in_a_dialog_carries_its_text_and_nothing_secret`)."""
    from test_gate_round3 import el, run

    yes = el(1, "button", "Yes", 60, 70, w=40)
    for dialog, asks in [(PROMPT, True), (None, False)]:
        shown = {**yes, "dialog": dialog} if dialog else yes
        ran, asked = run(monkeypatch, [shown], ['click 80 74\ndone "x"\n'])
        assert bool(asked) == asks, (dialog, asked)
        assert ("click 80 74" in ran) != asks


GERMAN = "Speichern unter bestätigen bericht.txt ist bereits vorhanden. Möchten Sie sie ersetzen?"


@pytest.mark.parametrize(
    ("button_id", "title"), [("CommandButton_6#0a1b2c3d", "Ja"), ("CommandButton_6", "はい"), ("6#00000001", "Oui")]
)
def test_yes_on_a_standard_windows_prompt_asks_in_any_language(monkeypatch, button_id, title):
    yes = {"role": "button", "title": title, "id": button_id, "dialog": GERMAN}
    v = verdict("click 5 5", [yes], confirmations=False)
    assert "may replace a file" in v.reason and v.action == "deny"
    monkeypatch.setenv("OPENDIVE_TEST_RUN", "1")
    assert "test run" in verdict("click 5 5", [yes]).reason


@pytest.mark.parametrize(
    "target",
    [
        {"role": "button", "title": "Nein", "id": "CommandButton_7#01", "dialog": GERMAN},
        {"role": "button", "title": "OK", "id": "60", "dialog": GERMAN},
        {"role": "button", "title": "Ja", "id": "CommandButton_6"},
        {"role": "cell", "title": "6", "id": "6", "dialog": "Calculator"},
    ],
)
def test_other_dialog_targets_are_not_a_replace_prompt(target):
    assert verdict("click 5 5", [target]).action == "allow"
