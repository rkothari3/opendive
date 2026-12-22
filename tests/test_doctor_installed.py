"""An installed copy (brain\\python.exe beside OpenDive.exe) is never told to pip install."""

import sys

import pytest

from opendive import cli


@pytest.mark.skipif(sys.platform != "win32", reason="Windows doctor rows")
@pytest.mark.parametrize("installed", [True, False])
def test_microphone_hint(monkeypatch, tmp_path, installed):
    (tmp_path / "brain").mkdir()
    if installed:
        (tmp_path / "OpenDive.exe").touch()
    monkeypatch.setattr(sys, "executable", str(tmp_path / "brain" / "python.exe"))
    monkeypatch.setitem(sys.modules, "sounddevice", None)
    hint = next(row[2] for row in cli._perm_checks_windows() if row[0] == "Microphone")
    assert ("pip" in hint) is not installed
