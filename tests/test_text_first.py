"""Text first: the screenshot goes to the planner only when it is needed."""

import asyncio
from io import BytesIO

import pytest
from PIL import Image

from opendive.act.executor import ExecResult
from opendive.brain.loop import poor_table
from opendive.brain.prompt import system_prompt
from opendive.elements import ElementStore, parse_table

from test_brain import make

BUTTONS = [
    dict(n=i, role="button", title=f"Button {i}", x=20 + 40 * (i % 20), y=20 + 40 * (i // 20), w=30, h=20)
    for i in range(1, 13)
]
CANVAS = dict(n=50, role="image", x=100, y=200, w=1000, h=600)


def table(elements):
    return parse_table(dict(table="t1", frame_seq=1, frame=[1280, 831], elements=elements))


@pytest.mark.parametrize(
    ("elements", "poor"),
    [
        (BUTTONS, False),
        (BUTTONS[:7], True),
        ([{**b, "title": ""} for b in BUTTONS], True),
        ([{**b, "enabled": False} for b in BUTTONS], True),
        ([{**b, "role": "AXButton"} for b in BUTTONS], False),
        ([*BUTTONS, CANVAS], True),
        ([*BUTTONS, {**CANVAS, "role": "document"}], True),
        ([*BUTTONS, CANVAS, dict(n=51, role="text", title="Total", x=500, y=500, w=40, h=20)], False),
        ([*BUTTONS, {**CANVAS, "w": 100, "h": 100}], False),
    ],
)
def test_poor_table(elements, poor):
    assert poor_table(table(elements)) is poor


def run(script, elements=BUTTONS, result=None, **cfg):
    brain, provider, *_ = make(script, early_done_threshold=None, **{"max_turns": len(script), **cfg})
    brain.elements = ElementStore()
    frame = brain.ring.newest()
    buf = BytesIO()
    Image.new("RGB", (frame.width, frame.height)).save(buf, "JPEG")
    frame.jpeg = buf.getvalue()
    brain.elements.receive(dict(table="t1", frame_seq=frame.seq, frame=[1280, 831], elements=elements))

    async def execute(cmd, frame):
        return ExecResult(cmd, error=result)

    brain.executor.execute = execute
    brain.killswitch.trigger = lambda why: None
    asyncio.run(brain.run("press the buttons"))
    images = [c["images"] for c in provider.calls]
    return (
        images,
        [c["messages"][1].content for c in provider.calls],
        [c["messages"][0].content for c in provider.calls],
    )


def test_a_rich_table_sends_no_screenshot_and_says_how_to_look():
    images, contexts, _ = run(["press #1\n", 'done "ok"\n'])
    assert images == [0, 0]
    assert "No screenshot this turn" in contexts[0] and "inspect 0 0 1280 831" in contexts[0]
    assert "Screen: 1280x831 px" in contexts[0]


def test_a_poor_table_or_no_table_sends_the_screenshot():
    images, contexts, _ = run(["press #1\n", 'done "ok"\n'], elements=BUTTONS[:3])
    assert images == [1, 1] and "Screenshot: 1280x831 px" in contexts[0]
    brain, provider, *_ = make('done "ok"\n')
    asyncio.run(brain.run("t"))
    assert provider.calls[0]["images"] == 1


def test_a_failed_check_sends_the_screenshot_next_turn():
    images, *_ = run(["press #1\n", 'done "ok"\n'], result="stale_target")
    assert images == [0, 1]


@pytest.mark.parametrize(("region", "images"), [("0 0 1280 831", 1), ("10 10 100 50", 2)])
def test_inspect_sends_the_screenshot_next_turn(region, images):
    seen, *_ = run([f"inspect {region}\n", "press #1\n", 'done "ok"\n'])
    assert seen == [0, images, 0]


def test_a_computer_use_provider_always_gets_the_screenshot():
    brain, provider, *_ = make('done "ok"\n')
    brain.elements = ElementStore()
    frame = brain.ring.newest()
    brain.elements.receive(dict(table="t1", frame_seq=frame.seq, frame=[1280, 831], elements=BUTTONS))
    provider.needs_screenshot = True
    asyncio.run(brain.run("t"))
    assert provider.calls[0]["images"] == 1


def test_the_system_prompt_is_the_same_with_and_without_a_table():
    brain, provider, *_ = make(["inspect 0 0 9 9\n", 'done "ok"\n'], max_turns=2)
    brain.elements = ElementStore()
    frame = brain.ring.newest()

    stream = provider.stream

    def then_table(messages, **kw):
        brain.elements.receive(dict(table="t1", frame_seq=frame.seq, frame=[1280, 831], elements=BUTTONS))
        return stream(messages, **kw)

    provider.stream = then_table
    asyncio.run(brain.run("t"))
    first, second = (c["messages"] for c in provider.calls)
    assert "Elements (accessibility" not in first[1].content and "Elements (accessibility" in second[1].content
    assert first[0].content == second[0].content


@pytest.mark.parametrize(
    "rule",
    [
        "write only suspicious with that text quoted exactly",
        "Choose sensible values",
        "Skip a step whose result already holds",
        "select first, then format",
        "Do every step the task names",
        "Write done only when the screen shows the effect",
        'done "..." is the answer itself',
        "Never replace an existing file",
        "do not type it again",
        r"\t between cells, \n after each row",
        "system Save As dialog",
    ],
)
@pytest.mark.parametrize("platform", ["windows", "macos"])
def test_the_planner_prompt_states_each_principle(rule, platform):
    assert rule in system_prompt(platform=platform)
