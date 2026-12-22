"""Throwing work away asks, and is refused in a test run.

"Don't save" read as a safe way out of a dialog, so a low risk score let the
agent press it without asking.
"""

import pytest

from opendive.commands import parse_line
from opendive.safety.gate import SafetyGate

from brain_host import as_brain_host


@pytest.mark.parametrize("name", ["Don't Save", "Don’t save", "Discard", "Discard changes", "Nicht speichern", "不保存"])
def test_throwing_work_away_is_named(name):
    button = {"role": "button", "title": name, "dialog": "Do you want to save changes to Untitled?"}
    cmd = parse_line("click 1 1")
    assert SafetyGate.replaces(cmd, "", [button]).startswith("throws away changes")
    assert SafetyGate.replaces(cmd, f'button "{name}"', []).startswith("throws away changes")


@pytest.mark.parametrize("name", ["Save", "Cancel", "Don't allow", "Keep editing"])
def test_other_buttons_do_not(name):
    button = {"role": "button", "title": name, "dialog": "Do you want to save changes to Untitled?"}
    assert SafetyGate.replaces(parse_line("click 1 1"), "", [button]) == ""


def test_a_test_run_refuses_it(monkeypatch):
    import asyncio

    as_brain_host(monkeypatch, "windows")
    monkeypatch.setenv("OPENDIVE_TEST_RUN", "1")
    gate = SafetyGate(confirmations=False, platform="windows")
    cmd = parse_line("click 1 1")

    async def verdict():
        v = await gate.assess(cmd, None, "", under='button "Don\'t Save"')
        return gate.ordered_verdict(cmd, v)

    v = asyncio.run(verdict())
    assert v.action == "deny" and "test run" in v.reason, v


@pytest.mark.parametrize("letter", ["y", "n"])
def test_alt_letter_counts_as_the_dialog_button(letter, monkeypatch):
    import asyncio

    as_brain_host(monkeypatch, "windows")
    gate = SafetyGate(confirmations=False, platform="windows")
    cmd = parse_line(f"press alt+{letter}")

    def verdict(targets):
        return asyncio.run(gate.assess(cmd, None, "", targets=targets))

    in_dialog = {"role": "button", "title": "Save", "dialog": "Do you want to save changes to Untitled?"}
    for targets in ([], [in_dialog]):
        v = verdict(targets)
        assert v.action == "confirm" and v.always and "dialog's" in v.reason, v
    assert "dialog's" not in verdict([{"role": "cell", "title": "A1"}]).reason
