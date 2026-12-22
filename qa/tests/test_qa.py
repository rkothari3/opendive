import time
from pathlib import Path

import pytest

from qa import brain, harness, sheet, tasks


STEP4 = {"calculator", "excel", "word", "wikipedia-excel", "explorer-drag", "vscode", "paint", "clock",
         "night-light", "amazon", "gmail-draft"}


def ctx(tmp_path: Path, **kw) -> tasks.Ctx:
    docs, scratch = tmp_path / "docs", tmp_path / "scratch"
    docs.mkdir()
    scratch.mkdir()
    return tasks.Ctx(scratch, docs, **kw)


def test_the_eleven_tasks_fill_and_keep_files_inside_scratch_or_documents(tmp_path):
    c = ctx(tmp_path)
    assert STEP4 <= set(tasks.TASKS)
    for t in tasks.TASKS.values():
        assert "{" not in c.fill(t.prompt)
        for a in t.allowed:
            assert Path(c.fill(a)).is_relative_to(tmp_path)


def test_documents_task_refuses_an_existing_file_and_cleanup_spares_it(tmp_path):
    c, t = ctx(tmp_path), tasks.TASKS["wikipedia-excel"]
    target = c.documents / tasks.BUILDINGS
    target.write_bytes(b"the user's")
    with pytest.raises(tasks.Precondition):
        t.setup(c)
    assert harness.cleanup(t, c, had={tasks.BUILDINGS}, started=0) == []
    assert harness.cleanup(t, c, had=set(), started=time.time() + 60) == []
    assert target.read_bytes() == b"the user's"
    assert harness.cleanup(t, c, had=set(), started=time.time() - 60) == [str(target)]


def test_word_check_reads_bold_and_bullets(tmp_path):
    c = ctx(tmp_path)
    tasks.make_docx(c.scratch / "list.docx", tasks.LINES)
    assert tasks.check_word(c)[0] is False
    (c.scratch / "list.docx").unlink()
    with tasks.zipfile.ZipFile(c.scratch / "list.docx", "w") as z:
        bullet = '<w:p><w:pPr><w:numPr><w:numId w:val="1"/></w:numPr></w:pPr></w:p>'
        z.writestr("word/document.xml", "<w:p><w:r><w:rPr><w:b/></w:rPr></w:r></w:p>" + bullet * 3)
    assert tasks.check_word(c)[0] is True


def test_file_checks(tmp_path):
    c = ctx(tmp_path)
    tasks.setup_explorer(c)
    assert tasks.check_explorer(c)[0] is False
    (c.scratch / "report.txt").rename(c.scratch / "Archive" / "report.txt")
    assert tasks.check_explorer(c)[0] is True
    assert tasks.check_excel(c)[0] is False
    assert tasks.check_paint(c)[0] is False


def test_night_light_byte():
    assert tasks.night_light_on(bytes(18) + b"\x15\x00")
    assert not tasks.night_light_on(bytes(18) + b"\x13\x00")


def test_sheet_places_actions_on_the_video_clock():
    events = [
        {"type": "turn", "t": 1.0, "wall": 101.0},
        {"type": "timing", "t": 5.0, "wall": 105.4, "command": "click 1 2", "turn": 1, "index": 0, "dispatched_t": 3.0},
        {"type": "run_done", "t": 5.0, "wall": 105.4, "status": "done", "summary": "ok"},
    ]
    s = sheet.build_sheet(events, video_start=99.0, length_s=8.0)
    assert s["rows"] == [{"n": 1, "command": "click 1 2", "duration": 2.0, "before": 3.8, "after": 5.8}]
    assert s["filmstrip"][5][1] == "Action 1: click 1 2"
    assert "click 1 2" in sheet.render_md(s, "do it", "frames")


def test_cost_is_null_not_zero():
    def usage(usd):
        return {"type": "usage", "cost_usd": usd}

    assert harness.cost_usd([{"type": "turn_done"}]) is None
    assert harness.cost_usd([usage(0.01), usage(0.02)]) == 0.03
    assert harness.cost_usd([usage(0.01), usage(None)]) is None
    assert harness.cost_usd([usage(0.0)]) == 0.0


@pytest.mark.parametrize(
    "target",
    ['button "Yes" in dialog "Confirm Save As"', 'button "Replace"', 'button "OK" in dialog "Overwrite it?"'],
)
def test_replacing_a_file_asks(monkeypatch, target):
    from opendive.safety import gate

    monkeypatch.setattr(gate, "risky", gate.risky)
    brain.harden("opendive")
    assert gate.SafetyGate.floor(None, target)


def test_a_user_config_cannot_turn_confirmations_off(tmp_path, monkeypatch):
    from opendive.config import load_config

    (tmp_path / "c.toml").write_text("confirmations = false\n", encoding="utf-8")
    for k, v in harness.brain_env("OPENDIVE").items():
        monkeypatch.setenv(k, v)
    assert load_config(tmp_path / "c.toml").confirmations is True


def test_changed_user_files_are_noticed(tmp_path):
    f = tmp_path / "a" / "mine.txt"
    f.parent.mkdir()
    f.write_text("mine", encoding="utf-8")
    before = harness.stamps(tmp_path)
    f.write_text("overwritten", encoding="utf-8")
    assert harness.stamps(tmp_path)[f] != before[f]


def test_accounts_are_scrubbed(tmp_path):
    (tmp_path / "client.log").write_text("to Someone@example.test now", encoding="utf-8")
    harness.scrub(tmp_path, ["someone@example.test"])
    assert (tmp_path / "client.log").read_text(encoding="utf-8") == "to <account1> now"


def test_screen_lock_is_exclusive(tmp_path):
    with harness.screen_lock(tmp_path / "l"):
        with pytest.raises(harness.Busy), harness.screen_lock(tmp_path / "l"):
            pass
    with harness.screen_lock(tmp_path / "l"):
        pass


def test_the_client_never_reads_the_harness_stdin(monkeypatch, tmp_path):
    seen = []

    class Client:
        def __init__(self, args, **kw):
            self.args, self.kw, self.wrote = args, kw, b""
            self.stdin = self
            seen.append(self)

        def write(self, b):
            self.wrote += b

        def close(self):
            pass

        def wait(self, timeout):
            return 0

        def poll(self):
            return 0

    monkeypatch.setattr(harness.subprocess, "Popen", Client)
    harness.drive(harness.Stack("opendive", [], tmp_path / "c", tmp_path, "X"), "p", "u", 1, False, None)
    c = seen[-1]
    assert c.kw["stdin"] == harness.subprocess.PIPE and c.wrote == b"yes\n"
    assert c.args[c.args.index("--mode") + 1] == "drive"


def test_first_action_skips_talk():
    events = [
        {"type": "turn", "t": 1.0, "wall": 101.0},
        {"type": "timing", "t": 9.0, "wall": 110.0, "command": 'say "hi"', "dispatched_t": 2.0},
        {"type": "timing", "t": 9.0, "wall": 110.0, "command": "click 1 2", "dispatched_t": 3.0},
    ]
    assert harness.first_action_s(events, t0=99.0) == 4.0
    assert harness.first_action_s(events[:2], t0=99.0) is None
