"""`platform` in session.create: the planner, the safety gate and instant
commands use ctrl shortcuts for Windows and Linux clients, cmd for macOS."""

import asyncio
import json
from types import SimpleNamespace

import pytest

from brain_host import as_brain_host
from ws_test_server import socket_dir, ws_connection

from opendive import instant, platforms
from opendive.brain.prompt import SYSTEM_PROMPT, GUIDE_PROMPT, system_prompt
from opendive.commands import parse_line
from opendive.config import Config
from opendive.safety.gate import SafetyGate
from opendive.server import Hub
from opendive.server.dispatch import WireGate
from opendive.server.session import PLATFORMS, Session
from test_server import frame, send, until


@pytest.mark.parametrize("platform", ["windows", "linux"])
def test_pc_prompts_use_ctrl_shortcuts(platform):
    p = system_prompt(platform=platform)
    assert f"operates a {platform.capitalize()} computer" in p
    for mac in ("cmd+l", "cmd+t", "cmd+space", "cmd+tab", "cmd+shift+t", "cmd+o", "cmd+shift+/", "macOS"):
        assert mac not in p, mac
    for pc in ("ctrl+l", "ctrl+t", "alt+tab", "ctrl+shift+t", "ctrl+o", "ctrl is the shortcut key"):
        assert pc in p, pc
    assert "Never send, delete, buy, post or submit" in p
    guide = system_prompt(platform=platform, guide=True)
    assert "their Mac" not in guide
    assert ("things on their PC." if platform == "windows" else "things on their Linux computer.") in guide


def test_macos_prompt_and_the_fallback_to_the_brains_own_os(monkeypatch):
    mac = system_prompt(platform="macos")
    assert "operates a macOS computer" in mac and "cmd+l" in mac
    assert system_prompt(guide=True, platform="macos") == GUIDE_PROMPT
    with pytest.raises(ValueError):
        system_prompt(platform="amiga")
    monkeypatch.setattr(platforms, "sys", SimpleNamespace(platform="darwin"))
    assert system_prompt() == mac
    monkeypatch.setattr(platforms, "sys", SimpleNamespace(platform="win32"))
    assert system_prompt() == system_prompt(platform="windows")
    assert SYSTEM_PROMPT in (mac, system_prompt(platform="windows"))
    assert "0-1000 grid" in system_prompt("norm1000", platform="windows")


def test_session_create_reads_the_platform(monkeypatch):
    async def create(**extra):
        s = Session(Config(provider="fake", decider="fake"))
        try:
            await s.create({"mode": "dry-run", "modes": ["dry-run"], **extra})
            return s.platform, s.brain().cfg.platform, WireGate(s, None)
        finally:
            s.tasks.close()

    as_brain_host(monkeypatch, "windows")
    platform, planner, gate = asyncio.run(create(platform="windows"))
    assert (platform, planner, gate.platform) == ("windows", "windows", "windows")
    assert {"shift", "forwarddelete"} in gate.confirm_combos
    as_brain_host(monkeypatch, "macos")
    platform, planner, gate = asyncio.run(create())
    assert (platform, planner, gate.platform) == (None, None, "macos"), "absent: the brain's own OS"
    assert {"shift", "forwarddelete"} not in gate.confirm_combos
    with pytest.raises(ValueError):
        asyncio.run(create(platform="beos"))
    with pytest.raises(ValueError):
        asyncio.run(create(platform=["windows"]))
    assert PLATFORMS == ("macos", "windows", "linux")


def test_gate_uses_the_clients_platform_not_the_brains(monkeypatch):
    as_brain_host(monkeypatch, "windows")
    win = SafetyGate(platform="windows")
    assert win.rule_check(parse_line("press shift+del")).action == "confirm"
    for line in ("press alt+f4", "press win+r", "press win+l"):
        assert win.rule_check(parse_line(line)) is None, line
    assert win.rule_check(parse_line("press cmd+backspace")).action == "confirm", "macOS rules still hold"
    assert win.rule_check(parse_line('type "del /f /s /q *"')).action == "deny"
    assert not win.needs_risk_check(parse_line("press ctrl+l"))
    assert win.needs_risk_check(parse_line("press cmd+l")), "Win+L is not a navigation shortcut"

    as_brain_host(monkeypatch, "linux")
    assert platforms.local_platform() == "macos"
    linux = SafetyGate(platform="linux")
    assert linux.platform == "linux"
    assert linux.rule_check(parse_line("press shift+del")).action == "confirm"

    as_brain_host(monkeypatch, "macos")
    mac = SafetyGate(platform="macos")
    assert mac.rule_check(parse_line("press shift+del")) is None
    assert mac.rule_check(parse_line('type "del /f /s /q *"')) is None
    assert mac.needs_risk_check(parse_line("press ctrl+l"))
    assert not mac.needs_risk_check(parse_line("press cmd+l"))
    with pytest.raises(ValueError):
        SafetyGate(platform="os2")


def test_instant_zoom_uses_ctrl_off_macos():
    assert instant.match("zoom in", platform="macos").keys == ("cmd", "=")
    assert instant.match("zoom in", platform="windows").keys == ("control", "=")
    assert instant.match("zoom out", platform="linux").keys == ("control", "-")
    assert instant.match("next tab", platform="windows").keys == ("control", "tab")


def test_a_windows_session_plans_ctrl_end_to_end(monkeypatch):
    as_brain_host(monkeypatch, "windows")

    async def run():
        hub = Hub(Config(provider="fake", decider="fake", stt="fake:search"))
        with socket_dir() as tmp:
            async with ws_connection(hub.websocket, tmp + "/ws") as ws:
                await send(ws, "session.create", mode="dry-run", modes=["dry-run"], platform="windows")
                await until(ws, "session.created", brain="opendive/0.2")
                await ws.send(frame())
                await send(ws, "media.frame.meta", seq=17, display=1)
                s = next(iter(hub.sessions))
                await s.ring.wait_first()
                await send(ws, "input.text.append", text="zoom in")
                async with asyncio.timeout(5):
                    while True:
                        event = json.loads(await ws.recv())
                        if event["type"] == "computer.commands":
                            return [c["line"] for c in event["data"]["cmds"]]

    lines = asyncio.run(run())
    assert lines == ["press control+="], lines
