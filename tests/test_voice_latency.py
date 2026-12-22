"""Speech end to first action, from the session log to the QA median."""

import array
import asyncio
import json
import math

from opendive.audio import FakeSTT
from opendive.live import LiveAgent
from opendive.live.base import LiveEvent
from opendive.live.fake import FakeLiveBackend
from opendive.server import session as session_mod
from opendive.telemetry import Telemetry, read_run
from qa.__main__ import main
from test_drive_draw_and_turns import _session

TONE = array.array("h", (int(8000 * math.sin(2 * math.pi * 440 * i / 24000)) for i in range(24000))).tobytes()


def _logged(tmp_path, monkeypatch, heard="scroll down"):
    monkeypatch.setattr(session_mod, "make_stt", lambda *a, **k: FakeSTT(heard))
    s = _session("dry-run")
    s.local = True
    s.telemetry = Telemetry(tmp_path, s.clock)
    return s


def _first_actions(s):
    return [r for r in read_run(s.telemetry.path) if r["type"] == "first_action"]


async def _talk(s):
    s.audio.extend(TONE)
    await s.receive(json.dumps({"type": "input.audio.end", "data": {}}))
    await s.transcription
    await s.job


def test_push_to_talk_logs_one_first_action(tmp_path, monkeypatch):
    s = _logged(tmp_path, monkeypatch)
    asyncio.run(_talk(s))
    [rec] = _first_actions(s)
    assert rec["source"] == "talk" and 0 <= rec["ms"] < 30_000


def test_typed_requests_are_not_timed(tmp_path, monkeypatch):
    s = _logged(tmp_path, monkeypatch)
    s.speech_end = (s.clock.now() - 5, "talk")

    async def typed():
        await s.receive(json.dumps({"type": "input.text.append", "data": {"text": "scroll down"}}))
        await s.job

    asyncio.run(typed())
    assert _first_actions(s) == []


def test_live_speech_end_is_the_provider_activity_end(tmp_path, monkeypatch):
    s = _logged(tmp_path, monkeypatch)

    async def go():
        agent = LiveAgent(s, FakeLiveBackend(), None, None)
        await agent._on_event(LiveEvent("activity", active=True))
        assert s.speech_end is None
        await agent._on_event(LiveEvent("activity", active=False))

    asyncio.run(go())
    assert s.speech_end[1] == "live"


def test_qa_voice_prints_the_median_per_source(tmp_path, capsys):
    rows = [("talk", 100), ("talk", 900), ("talk", 300), ("live", 250)]
    log = "".join(json.dumps({"t": 0, "type": "first_action", "source": src, "ms": ms}) + "\n" for src, ms in rows)
    (tmp_path / "a.jsonl").write_text(log + '{"t": 1, "ty', encoding="utf-8")
    assert main(["voice", str(tmp_path)]) == 0
    out = capsys.readouterr().out
    assert "talk: 3 requests, median 300 ms" in out and "live: 1 request, median 250 ms" in out


def test_qa_voice_says_when_there_is_nothing(tmp_path, capsys):
    assert main(["voice", str(tmp_path)]) == 1
    assert "log_sessions" in capsys.readouterr().out
