"""_settle and the frame that beats the acknowledgement (docs/perf.md, "Two-tier safety check").

A client's next frame can reach the brain before the acknowledgement of the
input it shows. That frame differs from the one before, the next one does
not, and a settle that only counts frames arriving after the acknowledgement
waited its whole timeout. Frames now say when they were captured (meta
`captured`, the client clock, like the ack's `at`): one captured after the
input counts however early it arrives, one captured before never counts.

No TCP, model or OS input: real WebSocket frames against a fake planner.
"""

import asyncio
import json
import time
from io import BytesIO

from PIL import Image

from brain_host import as_brain_host
from opendive.brain.loop import Brain
from opendive.capture.ring import FrameRing, shows_after
from opendive.decide.fake import FakeDecider
from opendive.providers.fake import FakeProvider
from opendive.server.session import HEADER
from opendive.types import Frame
from test_server import client, send, until

TIMEOUT = 1.5


def jpeg(color):
    buf = BytesIO()
    Image.new("RGB", (128, 96), color).save(buf, "JPEG")
    return buf.getvalue()


async def frame(ws, seq, ts, color, captured=None):
    await ws.send(HEADER.pack(1, ts, seq) + jpeg(color))
    extra = {} if captured is None else {"captured": captured}
    await send(ws, "media.frame.meta", seq=seq, display=7, **extra)


def click_then_done(monkeypatch):
    class Planner(FakeProvider):
        async def stream(self, *a, **kw):
            first, self.acted = not getattr(self, "acted", False), True
            for line in ("click 10 10", 'done "clicked"') if first else ('done "clicked"',):
                yield line + "\n"

    monkeypatch.setattr("opendive.server.session.get_provider", lambda *_: Planner())
    monkeypatch.setattr(
        "opendive.server.session.get_decider",
        lambda *_: FakeDecider({"step_done": 0.95, "risk": 0, "needs_replan": 0.05}),
    )


def run_click(monkeypatch, before_ack, after_ack):
    """Seconds from the click's acknowledgement to the task's end.
    `before_ack` / `after_ack`: frames (seq, ts, color, captured) sent around
    the ack, whose `at` is 1.5 on the client clock."""
    as_brain_host(monkeypatch, "macos")
    click_then_done(monkeypatch)
    monkeypatch.setenv("OPENROUTER_API_KEY", "test-key")

    async def go():
        async with client("background", platform="macos") as (ws, s):
            s.cfg.provider = "openrouter:test/planner"
            s.cfg.app_response_timeout_s = TIMEOUT
            await send(ws, "input.text.append", text="click the button")
            c = (await until(ws, "computer.commands"))["cmds"][0]
            assert c["line"] == "click 10 10"
            for f in before_ack:
                await frame(ws, *f)
            await asyncio.sleep(0.05)
            await send(ws, "computer.command.results", results=[dict(cmd_id=c["cmd_id"], at=1.5, ok=True)])
            acked = time.monotonic()
            await asyncio.sleep(0.05)
            for f in after_ack:
                await frame(ws, *f)
            done = (await until(ws, "computer.commands"))["cmds"][0]
            assert done["line"] == 'done "clicked"'
            await send(ws, "computer.command.results", results=[dict(cmd_id=done["cmd_id"], at=3.5, ok=True)])
            async with asyncio.timeout(3 * TIMEOUT):
                while (event := json.loads(await ws.recv()))["data"].get("state") != "done":
                    for again in event["data"].get("cmds", []):
                        assert again["line"] == 'done "clicked"'
                        await send(ws, "computer.command.results", results=[dict(cmd_id=again["cmd_id"], at=4, ok=True)])
            return time.monotonic() - acked

    return asyncio.run(go())


def test_heartbeat_before_ack_settles_at_once(monkeypatch):
    elapsed = run_click(
        monkeypatch,
        before_ack=[(18, 2.0, "black", 1.9)],
        after_ack=[(19, 3.0, "black", 2.9)],
    )
    assert elapsed < TIMEOUT / 2


def test_frame_captured_before_the_input_never_settles(monkeypatch):
    elapsed = run_click(monkeypatch, before_ack=[], after_ack=[(18, 1.45, "black", 1.4)])
    assert elapsed >= TIMEOUT


def test_older_client_without_captured_keeps_the_ack_rule(monkeypatch):
    early = run_click(monkeypatch, before_ack=[(18, 2.0, "black")], after_ack=[(19, 3.0, "black")])
    assert early >= TIMEOUT
    late = run_click(monkeypatch, before_ack=[], after_ack=[(18, 2.0, "black")])
    assert late < TIMEOUT / 2


def test_shows_after_rules():
    def f(t, captured=None):
        return Frame(b"", 1, 1, t, meta={} if captured is None else {"captured": captured})

    ack_t, at = 10.0, 1.5
    assert shows_after(f(9.9, captured=1.6), ack_t, at)
    assert not shows_after(f(10.5, captured=1.4), ack_t, at)
    assert shows_after(f(10.5), ack_t, at) and not shows_after(f(9.9), ack_t, at)
    assert not shows_after(f(9.9, captured=1.6), ack_t, None)
    assert not shows_after(f(9.9, captured=True), ack_t, at)


def test_ring_waits_by_capture_time():
    async def go():
        ring = FrameRing(4)
        ring.push(Frame(b"", 1, 1, 9.9, changed=True, meta={"captured": 1.6}))
        f = await ring.wait_change_after(10.0, 0.05, client_t=1.5)
        assert f is not None and f.seq == 1
        assert await ring.wait_change_after(10.0, 0.05) is None

    asyncio.run(go())


def click_then_done_brain(captured):
    """A brain whose `click; done` gets one changed frame while the click is
    in flight: it reaches the ring before the ack (session time earlier than
    the ack's), with `captured` on the client clock; the client posted the
    click at 1.5 on that clock. Returns the run's result and the planner."""
    from test_brain import _live

    brain, provider, _, _ = _live(
        ['click 746 519\ndone "submitted"\n', 'done "already submitted"\n'],
        decider=FakeDecider({"risk": 0, "step_done": 0.9}),
        early_done_threshold=None,
    )
    run = brain.executor.execute

    async def execute(cmd, frame):
        res = await run(cmd, frame)
        if cmd.verb == "click":
            arrived = brain.clock.now()
            brain.ring.push(Frame(b"\xff\xd8moved", 1280, 831, arrived, meta={"captured": captured}))
            res.posted_client_t, res.posted_t = 1.5, arrived + 0.05
        return res

    brain.executor.execute = execute
    return asyncio.run(brain.run("submit the form")), provider


def test_frame_captured_after_the_click_but_before_the_ack_is_a_change_for_done():
    result, provider = click_then_done_brain(captured=1.6)
    assert result.status == "done" and result.summary == "submitted" and len(provider.calls) == 1


def test_frame_captured_at_the_clicks_own_time_is_a_change_for_done():
    result, provider = click_then_done_brain(captured=1.5)
    assert result.status == "done" and result.summary == "submitted" and len(provider.calls) == 1


def test_frame_captured_before_the_click_is_no_change_for_done():
    result, provider = click_then_done_brain(captured=1.4)
    assert len(provider.calls) == 2, result
    assert "No visible screen change after click 746 519" in provider.calls[1]["messages"][1].content
    assert result.status == "done" and result.summary == "already submitted"


def test_session_drops_a_captured_time_after_the_frame_ts(monkeypatch):
    async def go():
        async with client("background", platform="macos") as (ws, s):
            await frame(ws, 18, 2.0, "black", captured=2.5)
            await frame(ws, 19, 3.0, "white", captured=2.9)
            await asyncio.sleep(0.1)
            return {f.seq: f.meta.get("captured") for f in s.ring.latest(4)}

    seen = asyncio.run(go())
    assert seen[18] is None and seen[19] == 2.9


def test_capture_time_that_arrives_after_the_frame_wakes_a_waiting_settle(monkeypatch):
    async def go():
        async with client("background", platform="macos") as (ws, s):
            await ws.send(HEADER.pack(1, 2.0, 18) + jpeg("black"))
            await until_frame(s, 18)
            waiter = asyncio.create_task(s.ring.wait_change_after(1e9, 5, client_t=1.5))
            await asyncio.sleep(0.05)
            assert not waiter.done()
            start = time.monotonic()
            await send(ws, "media.frame.meta", seq=18, display=7, captured=1.9)
            found = await asyncio.wait_for(waiter, 5)
            return found and found.seq, time.monotonic() - start

    seq, took = asyncio.run(go())
    assert seq == 18 and took < 1


async def until_frame(s, seq):
    for _ in range(200):
        if any(f.seq == seq for f in s.ring.latest(4)):
            return
        await asyncio.sleep(0.01)
    raise AssertionError(f"frame {seq} never reached the ring")


def test_careful_waits_for_the_screen_to_stop_changing():
    class Ring:
        def __init__(self, busy_for):
            self.left, self.n = busy_for, 0

        @property
        def changes(self):
            if self.left:
                self.left -= 1
                self.n += 1
            return self.n

    async def reads(busy_for, limit_s):
        brain = object.__new__(Brain)
        brain.ring = Ring(busy_for)
        await brain._wait_still(quiet_s=0.01, limit_s=limit_s)
        return brain.ring.left

    assert asyncio.run(reads(4, 5.0)) == 0
    assert asyncio.run(reads(10_000, 0.05)) > 0
