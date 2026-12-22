"""Common Windows commands: one key chord, matched without a model."""

import asyncio

import pytest
from brain_host import as_brain_host

from opendive import instant
from opendive.commands import Command, parse_line
from opendive.safety.gate import SafetyGate


@pytest.mark.parametrize(
    ("text", "lines"),
    [
        ("save", ["press control+s"]),
        ("Save the file.", ["press control+s"]),
        ("switch app", ["press alt+tab"]),
        ("switch to the last window", ["press alt+tab"]),
        ("alt tab", ["press alt+tab"]),
        ("snap left", ["press cmd+left"]),
        ("snap this window to the right", ["press cmd+right"]),
        ("maximise", ["press cmd+up"]),
        ("maximize the window", ["press cmd+up"]),
        ("minimise", ["press cmd+down"]),
        ("please minimize this window", ["press cmd+down"]),
        ("volume up", ["press volumeup"] * 5),
        ("turn the volume down", ["press volumedown"] * 5),
        ("louder", ["press volumeup"] * 5),
        ("mute", ["press mute"]),
        ("mute the sound", ["press mute"]),
        ("unmute", ["press volumeup"]),
    ],
)
def test_windows_commands_need_no_model(text, lines):
    intent = instant.match(text, platform="windows")
    assert intent is not None, text
    assert instant.plan(intent, 640, 400) == lines
    assert all(isinstance(parse_line(line, width=640, height=400), Command) for line in lines)


@pytest.mark.parametrize(
    "text",
    [
        "save as report.txt",
        "save the changes to the server",
        "mute Anna",
        "switch to Chrome",
        "snap a photo",
        "minimise the risk",
        "turn up the heat",
        "say 'volume up'",
    ],
)
def test_longer_requests_still_go_to_the_model(text):
    assert instant.match(text, platform="windows") is None


def test_window_and_volume_keys_are_windows_only():
    for text in ("snap left", "minimise", "volume up", "mute", "switch app"):
        assert instant.match(text, platform="macos") is None
    assert instant.match("save", platform="macos").keys == ("cmd", "s")


def test_the_gate_treats_them_like_any_model_line(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    gate = SafetyGate(platform="windows")
    for text in ("save", "switch app", "snap left", "snap right", "maximise", "minimise", "volume up", "mute"):
        line = instant.plan(instant.match(text, platform="windows"), 640, 400)[0]
        verdict = asyncio.run(gate.check(parse_line(line, width=640, height=400)))
        assert verdict.action == "allow", (line, verdict)
