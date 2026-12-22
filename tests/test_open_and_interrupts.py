"""Real Calculator and Clock runs: an app that reports another name, `press @`, and refused lines."""

import asyncio
from io import BytesIO

import httpx
import pytest
from PIL import Image

from brain_host import as_brain_host
from test_brain import clicks, make
from test_gate_round3 import run
from test_gate_round5 import el

from opendive.commands import LineParser, parse_line
from opendive.decide.fake import FakeDecider
from opendive.open_links import link_error
from opendive.providers import _http
from opendive.providers.base import ProviderError
from opendive.safety.gate import SafetyGate
from opendive.server.dispatch import stale
from opendive.types import Frame


def test_press_of_a_character_types_it():
    cmd = parse_line("press @", width=100, height=100)
    assert cmd.verb == "type" and cmd.args["text"] == "@" and cmd.raw == 'type "@"'


def test_an_app_that_reports_another_name_is_in_front_once_seen():
    brain, *_ = make(['done "x"\n'])
    brain.cfg.dry_run = False
    brain.frontmost_app = lambda: "time"
    brain._opened, brain._opened_as = "Clock", None
    assert "not in front" in brain._app_check()
    brain._opened_as = "time"
    assert brain._app_check() is None


def test_only_the_user_counts_as_a_takeover():
    brain, *_ = make(['done "x"\n'])
    brain.interrupt("command rejected")
    assert brain.interrupted.is_set() and not brain._took_over
    brain.interrupt()
    assert brain._took_over


def test_done_after_only_opening_an_app_is_asked_for_proof():
    brain, provider, *_ = make(['open "Clock"\n', 'done "a timer is running"\n'], app_client=True)
    brain.cfg.dry_run, brain.cfg.max_turns = False, 6
    result = asyncio.run(brain.run("start a 10 minute timer"))
    assert "only opened an app" in provider.calls[2]["messages"][1].content
    assert len(provider.calls) == 4, result


def test_a_line_that_ends_in_return_is_text_and_then_a_checked_return():
    path = r'type "C:\Users\me\x\n"' + "\n"
    text, enter = LineParser(width=100, height=100).feed(path)
    assert text.args["text"] == r"C:\Users\me\x" and text.raw == r'type "C:\\Users\\me\\x"'
    assert enter.raw == "press return" and enter.index == text.index + 1
    assert len(LineParser(width=100, height=100).feed('type "a\\tb\\n"\n')) == 1


def test_a_folder_path_may_be_opened_and_a_file_link_may_not():
    assert link_error(r"C:\Users\me\Reports") is None
    assert link_error("file:///C:/x.exe")


def test_a_busy_model_is_asked_again(monkeypatch):
    answers = [503, 503, 200]

    def reply(request):
        code = answers.pop(0)
        return httpx.Response(code, text='data: {"ok": 1}\n\n' if code == 200 else "busy")

    monkeypatch.setattr(_http, "RETRY_WAITS_S", (0, 0, 0))
    monkeypatch.setattr(_http, "client", lambda _: httpx.AsyncClient(transport=httpx.MockTransport(reply)))

    async def go():
        return [e async for e in _http.sse_json("https://x.test/v1", headers={}, payload={})]

    assert asyncio.run(go()) == [{"ok": 1}]
    answers[:] = [503] * 4
    with pytest.raises(ProviderError, match="503"):
        asyncio.run(go())


def test_a_hover_highlight_does_not_cancel_a_drag_but_a_moved_page_does():
    def shot(t, *rects, bg=30):
        im = Image.new("RGB", (400, 200), (bg,) * 3)
        for box, level in rects:
            im.paste((level,) * 3, box)
        buf = BytesIO()
        im.save(buf, "JPEG", quality=80)
        return Frame(buf.getvalue(), 400, 200, t, meta={"display": 1})

    drag = parse_line("drag 50 50 350 150", width=400, height=200)
    icon = ((45, 45, 55, 55), 220)
    old = shot(0.0, icon)
    assert not stale(drag, old, shot(2.0, icon, ((150, 80, 250, 120), 250)), 3.0)
    assert not stale(drag, old, shot(2.0, ((20, 20, 90, 90), 50), icon), 3.0)
    assert stale(drag, old, shot(2.0, ((45, 75, 55, 85), 220)), 3.0)
    assert not stale(parse_line("inspect 0 0 400 200", width=400, height=200), old, shot(2.0), 3.0)


def test_return_after_a_dialog_opened_looks_first_instead_of_asking(monkeypatch):
    path = 'press cmd+s\ntype "/tmp/house.png"\npress return\ndone "saved"\n'
    ran, asked = run(monkeypatch, [el(1, "button", "Save", 50, 50)], [path, 'done "saved"\n'])
    assert ran[:2] == ["press cmd+s", 'type "/tmp/house.png"'] and "press return" not in ran
    assert asked == []
    ran, asked = run(monkeypatch, [el(1, "button", "Save", 50, 50)], ["press return\n", 'done "saved"\n'])
    assert len(asked) == 1


def test_press_x3_is_three_presses():
    lines = LineParser(width=100, height=100).feed("press shift+down x3\n")
    bare = LineParser(width=100, height=100).feed("press shift+down 3\n")
    assert [c.args for c in bare] == [c.args for c in lines]
    assert [c.raw for c in lines] == ["press shift+down"] * 3 and [c.index for c in lines] == [0, 1, 2]


def test_lines_after_one_that_cannot_be_read_do_not_run():
    brain, provider, backend, _ = make(['press shift+nokey\nclick 10 10\ndone "x"\n', 'done "x"\n'])
    brain.cfg.dry_run = False
    asyncio.run(brain.run("t"))
    assert len(provider.calls) == 2 and "go on from there" in provider.calls[1]["messages"][1].content
    assert not clicks(backend)


@pytest.mark.parametrize(
    "app, title, action",
    [
        ("Code", "The editor is not accessible at this time.", "allow"),
        ("code.exe", "Terminal 1, powershell", "confirm"),
        ("chrome", "Rich editor", "confirm"),
    ],
)
def test_code_goes_into_a_code_editor_without_asking(monkeypatch, app, title, action):
    as_brain_host(monkeypatch, "windows")
    gate = SafetyGate(FakeDecider({"risk": 0}), platform="windows")
    cmd = parse_line(r'type "if a:\n    b"')
    v = asyncio.run(gate.assess(cmd, targets=[{"role": "field", "title": title}], app=app))
    assert v.action == action
