"""Live's screen-on-demand (`look`) and its guards, with the fake backend."""

import asyncio
import json
from io import BytesIO
from unittest.mock import AsyncMock

import pytest
from PIL import Image, ImageDraw
from test_live import local_session

from opendive.live.agent import DUPLICATE, LIVE_PROMPT, NUDGE, element_text, window_box
from opendive.live.base import LiveEvent, Usage
from opendive.live.gemini import GeminiLiveBackend
from opendive.types import Frame


def frame(s, *marks, size=(1280, 831)) -> None:
    """Push a screen with black boxes at `marks`."""
    img = Image.new("RGB", size, "white")
    for box in marks:
        ImageDraw.Draw(img).rectangle(box, fill="black")
    buf = BytesIO()
    img.save(buf, "JPEG")
    s.ring.push(Frame(buf.getvalue(), *size, s.clock.now() + 1))


def live(test):
    """Run `test(session, agent, sent)` on a fake live session; `sent` collects
    what the model was given: pictures (image size) and texts."""

    async def run():
        s, _ = local_session()
        await s.live_start()
        a = s.live
        sent = {"pictures": [], "texts": [], "errors": []}

        async def send_frame(f, note=""):
            sent["pictures"].append(Image.open(BytesIO(f.jpeg)).size)
            return True

        async def send_text(text):
            sent["texts"].append(text)

        emit = s.emit

        async def record(event, **data):
            if event == "error":
                sent["errors"].append(data)
            await emit(event, **data)

        a.backend.send_frame, a.backend.send_text, s.emit = send_frame, send_text, record
        try:
            await test(s, a, sent)
        finally:
            await s.live_stop()

    asyncio.run(run())


async def call(a, name, call_id="c", **args) -> dict:
    """One tool call from the model, through the same event path."""
    before = len(a.backend.results)
    await a._on_event(LiveEvent("tool_call", call_id=call_id, name=name, args=args))
    await asyncio.gather(*list(a.tasks))
    assert len(a.backend.results) == before + 1
    return a.backend.results[-1][1]


async def says(a, heard="", reply="") -> None:
    """One turn: what the user said, what the model said back, turn over."""
    if heard:
        await a._on_event(LiveEvent("transcript_in", text=heard, final=True))
    if reply:
        await a._on_event(LiveEvent("transcript_out", text=reply))
    await a._on_event(LiveEvent("turn_complete"))


def test_no_picture_is_sent_until_the_model_looks_and_only_when_the_screen_changed():
    async def test(s, a, sent):
        frame(s, (10, 10, 60, 60))
        await asyncio.sleep(0.05)
        assert sent["pictures"] == []
        first = await call(a, "look")
        again = await call(a, "look")
        frame(s, (10, 10, 60, 60), (400, 400, 500, 450))
        third = await call(a, "look")
        assert first["screen"] == third["screen"] == "new picture sent"
        assert again["screen"] == "unchanged since you last saw it" and "elements" not in again
        assert len(sent["pictures"]) == 2

    live(test)


def test_look_crops_to_the_target_window_scales_down_and_lists_elements_as_text():
    async def test(s, a, sent):
        frame(s, (150, 150, 400, 300), size=(2560, 1440))
        s.ax_windows, s.ax_frame = [[100, 100, 1600, 900]], [2560, 1440]
        result = await call(a, "look")
        assert sent["pictures"] == [(1280, 720)]
        assert "screen" in result and "@" not in result["elements"]

    live(test)
    assert window_box([[100, 100, 400, 300], [50, 200, 100, 100]], [800, 600], (800, 600)) == (50, 100, 500, 400)
    assert window_box([[100, 100, 400, 300]], [800, 600], (640, 480)) is None
    text = element_text(
        [
            {"role": "AXTextField", "title": "Name", "value": "Jev", "x": 10, "y": 10, "w": 20, "h": 10},
            {"role": "AXButton", "title": "Outside", "x": 900, "y": 10, "w": 20, "h": 10},
        ],
        (0, 0, 800, 600),
    )
    assert text == "TextField 'Name' = 'Jev'"


def test_an_act_that_changes_the_screen_comes_back_with_the_new_picture():
    async def test(s, a, sent):
        async def acts(lines):
            if "tab" in lines[0]:
                frame(s, (0, 0, 300, 300))
            return [f"{lines[0]} (ok)"]

        s.live_act = acts
        changed = await call(a, "act", lines=["press tab"])
        same = await call(a, "act", lines=["press escape"])
        assert changed["screen"] == "new picture sent" and len(sent["pictures"]) == 1
        assert same["screen"] == "unchanged"

    live(test)


def test_a_repeated_call_on_an_unchanged_screen_is_answered_and_never_reaches_the_session():
    async def test(s, a, sent):
        ran = []

        async def acts(lines):
            ran.append(lines[0])
            return [f"{lines[0]} (ok)"]

        s.live_act = acts
        await call(a, "act", lines=["press tab"])
        repeat = await call(a, "act", lines=["press tab"])
        assert repeat["error"] == DUPLICATE and len(ran) == 1
        await a._on_event(LiveEvent("activity", active=True))
        assert (await call(a, "act", lines=["press tab"]))["ok"] and len(ran) == 2
        frame(s, (0, 0, 300, 300))
        assert (await call(a, "act", lines=["press tab"]))["ok"] and len(ran) == 3

    live(test)


def test_a_turn_that_answers_in_words_gets_a_nudge_and_the_third_is_an_error():
    async def test(s, a, sent):
        await says(a, heard="open my mail", reply="Sure, opening it.")
        assert sent["texts"] == [NUDGE]
        await says(a, reply="I will.")
        assert sent["texts"] == [NUDGE, NUDGE] and not sent["errors"]
        await says(a, reply="Done.")
        assert len(sent["texts"]) == 2 and sent["errors"][0]["code"] == "live"

    live(test)


def test_silence_on_side_speech_and_words_after_a_call_are_not_nudged():
    async def test(s, a, sent):
        await says(a, heard="did you feed the cat")
        await says(a, reply="Task finished.")
        await a._on_event(LiveEvent("transcript_in", text="say hi", final=True))
        await call(a, "say", text="hi")
        await says(a, reply="Done.")
        assert sent["texts"] == []

    live(test)


def test_every_tool_response_restates_the_request():
    async def test(s, a, sent):
        await a._on_event(LiveEvent("transcript_in", text="write to Anna", final=True))
        first = await call(a, "say", call_id="1", text="ok")
        await says(a)
        await says(a, heard="hmm nice weather")
        second = await call(a, "task", call_id="2", op="status")
        assert first["request"] == "write to Anna"
        assert second["request"] == "write to Anna"

    live(test)


def test_a_delegated_result_comes_back_to_be_spoken():
    async def test(s, a, sent):
        t = s.tasks.add("sort the inbox")
        s.tasks.note("moved 12 messages", t.id)
        s.tasks.done(t.id)
        await a._watch_delegate(t.id)
        note = sent["texts"][0]
        assert "moved 12 messages" in note and "spoken" in note and "say" in note

    live(test)


def test_model_written_coordinates_are_refused():
    async def test(s, a, sent):
        for result in (await a.tool_draw(["arrow 40 40 80 80"]), await a.tool_act(["point 10 10"])):
            assert not result["ok"] and "raw coordinates" in result["error"]

    live(test)


@pytest.mark.parametrize("how", ["stop", "push-to-talk"])
def test_stop_and_push_to_talk_cut_the_reply_and_drop_what_arrives_late(how):
    async def test(s, a, sent):
        events, spoken, ran = [], [], []
        emit = s.emit

        async def record(event, **data):
            events.append((event, data))
            await emit(event, **data)

        async def media(kind, pcm):
            spoken.append(pcm)

        async def acts(lines):
            ran.append(lines[0])
            return [f"{lines[0]} (ok)"]

        s.emit, s.emit_media, s.live_act, a.speak = record, media, acts, True
        await a._on_event(LiveEvent("audio_out", audio=b"one"))
        if how == "stop":
            await s.stop()
        else:
            await s.receive(json.dumps({"type": "live.interrupt", "data": {}}))
        await asyncio.sleep(0)
        assert ("live.activity", {"who": "agent", "active": False, "interrupted": True}) in events
        await a._on_event(LiveEvent("audio_out", audio=b"late"))
        assert spoken == [b"one"]
        late = await call(a, "act", lines=["press tab"])
        assert late["error"] == "stopped by the user" and not ran
        await says(a)
        await a._on_event(LiveEvent("audio_out", audio=b"two"))
        assert spoken == [b"one", b"two"]
        await a._on_event(LiveEvent("interrupted"))
        assert not a.replying and not a.muted

    live(test)


def test_a_stop_between_turns_mutes_nothing_that_comes_next():
    async def test(s, a, sent):
        await s.stop()
        assert not a.muted

    live(test)


def test_cached_tokens_reach_the_usage_meter(monkeypatch):
    seen = []
    monkeypatch.setattr("opendive.live.agent.METER.record", lambda name, **kw: seen.append(kw))

    async def test(s, a, sent):
        await a._on_event(LiveEvent("usage", usage=Usage(in_text=100), args={"cached": 60}))

    live(test)
    assert seen[-1]["cached_tokens"] == 60


def test_prompt_tells_the_model_to_call_not_narrate():
    assert "without narrating" in LIVE_PROMPT
    assert "never only in speech" in LIVE_PROMPT
    assert "not addressed to OpenDive is not a request" in LIVE_PROMPT


def test_gemini_attaches_the_picture_to_the_tool_result_that_asked_for_it():
    async def run():
        backend = GeminiLiveBackend(api_key="k")
        backend.session = AsyncMock()
        await backend.send_frame(Frame(b"jpg", 2, 2, 0.0))
        await backend.send_tool_result("1", "look", {"ok": True})
        await backend.send_tool_result("2", "say", {"ok": True})
        return [c.args[0][0] for c in backend.session.send_tool_response.await_args_list]

    look, say = asyncio.run(run())
    assert look["parts"] == [{"inlineData": {"mimeType": "image/jpeg", "data": "anBn"}}]
    assert "parts" not in say
