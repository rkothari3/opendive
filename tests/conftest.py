"""Shared test setup.

Windows: the brain's tests below do not pass on Windows yet. Each one is
skipped there by name, with the reason, so the Windows job stays required and
blocks every other test (never the whole job). Tracked in issue #63 (Windows
and Linux: help wanted) on the public repo. Fix the cause, then delete the line.
"""

from __future__ import annotations

import sys
from pathlib import Path

import pytest

ISSUE = "issue #63"

POSIX_MODES = "checks POSIX file modes (0700 folders, 0600 files); Windows uses ACLs"

WINDOWS_KNOWN_FAILURES: dict[str, str] = {
    "tests/test_data_dir.py::test_brain_still_refuses_a_dir_others_could_write": POSIX_MODES,
    "tests/test_data_dir.py::test_brain_tightens_a_dir_others_could_only_read": POSIX_MODES,
    "tests/test_data_dir.py::test_task_store_creates_a_private_data_dir": POSIX_MODES,
    "tests/test_safety_tasks_capture.py::test_run_logs_are_owner_only": POSIX_MODES,
}


def pytest_collection_modifyitems(config: pytest.Config, items: list[pytest.Item]) -> None:
    if sys.platform != "win32":
        return
    for item in items:
        reason = WINDOWS_KNOWN_FAILURES.get(item.nodeid.split("[", 1)[0].replace("\\", "/"))
        if reason:
            item.add_marker(pytest.mark.skip(reason=f"Windows: {reason} ({ISSUE})"))


GATE_TESTS = ("tests/test_gate_", "tests/test_hold_", "tests/test_safety_tasks_capture.py")


@pytest.fixture(autouse=True)
def _leave_the_real_data_dir_alone(monkeypatch: pytest.MonkeyPatch):
    """Tests that start a brain under the real home must not change its ACL."""
    from opendive import winacl

    real, protect = Path.home() / ".opendive", winacl.protect
    monkeypatch.setattr(winacl, "protect", lambda p: None if Path(p) == real else protect(p))


@pytest.fixture(autouse=True)
def _tests_do_not_depend_on_the_host(request: pytest.FixtureRequest, monkeypatch: pytest.MonkeyPatch):
    import brain_host

    from opendive import config, wincred
    from opendive.safety import gate
    from opendive.safety.gate import SafetyGate

    for name in (n for envs in config.DEFAULT_KEY_ENVS.values() for n in envs):
        monkeypatch.delenv(name, raising=False)
    if request.node.module.__name__ != "test_wincred":
        monkeypatch.setattr(wincred, "read", lambda name: None)
    monkeypatch.setattr(config, "_chatgpt_signed_in", lambda cfg: False)
    monkeypatch.setattr(config, "_local_models", lambda cfg, vendor: [])

    gate_test = request.node.nodeid.replace("\\", "/").startswith(GATE_TESTS)
    if gate_test:
        brain_host.as_brain_host(monkeypatch, "macos")
    problems: list[str] = []
    original = SafetyGate.__init__
    original_combo = SafetyGate._combo

    def always_asks(keys: set[str], confirm: list[set[str]], send: list[set[str]]) -> str | None:
        if any(c <= keys for c in confirm):
            return "deletes"
        return "sends" if any(c <= keys for c in send) else None

    def combo(self, keys: set[str]):
        if getattr(self, "_test_platformless", False) and not brain_host.pinned():
            mac = always_asks(keys, gate.CONFIRM_COMBOS, gate.SEND_COMBOS)
            pc = always_asks(keys, gate.CONFIRM_COMBOS + gate.WINDOWS_CONFIRM_COMBOS, gate.WINDOWS_SEND_COMBOS)
            if mac != pc:
                problems.append(
                    f"a SafetyGate without a platform checks {'+'.join(sorted(keys))}, which asks on one OS "
                    "and not the other: pass platform= and call brain_host.as_brain_host(monkeypatch, platform)"
                )
        return original_combo(self, keys)

    def checked(self, *args, platform=None, **kw):
        self._test_platformless = platform is None
        if platform is None:
            if gate_test:
                problems.append("a SafetyGate without a platform: pass platform=, or platform in session.create")
        elif brain_host.HOST is None:
            problems.append(
                f"a {platform} gate in a brain that reads key names like the OS running the test: "
                f"call brain_host.as_brain_host(monkeypatch, {platform!r}) before building it"
            )
        elif (platform == "windows") != brain_host.reads_windows_keys():
            host = "a Windows brain" if brain_host.reads_windows_keys() else "a Mac or Linux brain"
            problems.append(
                f"a {platform} gate while the brain reads key names like {host}: "
                f"call brain_host.as_brain_host(monkeypatch, {platform!r})"
            )
        original(self, *args, platform=platform, **kw)

    monkeypatch.setattr(SafetyGate, "__init__", checked)
    monkeypatch.setattr(SafetyGate, "_combo", combo)
    yield
    if problems:
        pytest.fail("this test depends on the OS it runs on:\n  " + "\n  ".join(sorted(set(problems))))


@pytest.fixture
def logged_confirm_text(monkeypatch):
    """The confirm card says the raw line plus its target, as the gate saw it, so a
    test about what the gate asks about can read which line it was."""
    from opendive.commands import describe_command
    from opendive.server import dispatch

    def text(cmd, verdict, app):
        reason = verdict.reason
        target = reason.removeprefix("target is ") if reason.startswith("target is ") else (
            reason if reason.startswith("the focused element") else ""
        )
        return f"{cmd.raw} ({target})" if target else describe_command(cmd)

    monkeypatch.setattr(dispatch, "confirm_text", text)
