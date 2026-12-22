"""Windows ACLs, checked on files these tests create in a temp folder."""

import subprocess
import sys

import pytest

from opendive import winacl

pytestmark = pytest.mark.skipif(sys.platform != "win32", reason="Windows ACLs")

EVERYONE, USERS = "*S-1-1-0", "*S-1-5-32-545"


def grant(path, spec):
    subprocess.run(["icacls", str(path), "/grant", spec], check=True, capture_output=True)


def sids(path):
    adv, k32 = winacl._api()
    _, aces = winacl._read(adv, k32, str(path))
    return {sid for _, _, _, sid in aces}


def only_three(path):
    adv, k32 = winacl._api()
    return sids(path) == {winacl._user_sid(adv, k32), "S-1-5-18", "S-1-5-32-544"}


@pytest.mark.parametrize("who", [USERS, EVERYONE])
@pytest.mark.parametrize("right", ["(W)", "(M)", "(F)", "(D)", "(WDAC)"])
def test_a_file_others_can_change_is_refused(tmp_path, who, right):
    f = tmp_path / "codex.exe"
    f.write_bytes(b"x")
    winacl.protect(f)
    assert winacl.untrusted_reason(f) is None
    grant(f, f"{who}:{right}")
    assert winacl.untrusted_reason(f) == "another account can change it"


def test_read_access_and_inherit_only_entries_are_fine(tmp_path):
    winacl.protect(tmp_path)
    grant(tmp_path, f"{USERS}:(RX)")
    grant(tmp_path, f"{USERS}:(OI)(CI)(IO)(M)")
    assert winacl.untrusted_reason(tmp_path) is None


def test_missing_and_network_paths_fail_closed(tmp_path):
    assert winacl.untrusted_reason(tmp_path / "nothing")
    assert winacl.untrusted_reason(r"\\server\share\codex.exe") == "it is on a network drive"


def test_a_normal_per_user_folder_passes(tmp_path):
    f = tmp_path / "codex.exe"
    f.write_bytes(b"x")
    assert winacl.untrusted_reason(f) is None
    assert winacl.untrusted_reason(tmp_path) is None


def test_private_dir_protects_what_it_creates_and_nothing_else(tmp_path):
    grant(tmp_path, f"{USERS}:(OI)(CI)(RX)")
    before = sids(tmp_path)
    winacl.private_dir(tmp_path)
    assert sids(tmp_path) == before
    winacl.private_dir(tmp_path / "a" / "b")
    (tmp_path / "a" / "b" / "log").write_text("x")
    assert all(only_three(tmp_path / p) for p in ("a", "a/b", "a/b/log"))


def test_every_private_writer_leaves_only_the_three_sids(tmp_path, monkeypatch):
    from opendive.app_notes import AppNotes
    from opendive.clock import SessionClock
    from opendive.tasks import TaskStore
    from opendive.telemetry import Telemetry

    grant(tmp_path, f"{USERS}:(OI)(CI)(M)")
    log = Telemetry(tmp_path, SessionClock())
    log.close()
    assert only_three(log.path)

    notes = AppNotes(tmp_path / "notes.json")
    notes.add("Notepad", "one")
    assert only_three(notes.path)

    TaskStore(tmp_path / "data" / "tasks.db").close()
    assert only_three(tmp_path / "data" / "tasks.db")
