"""Only the app that started the brain gets a session."""

import asyncio

import pytest
from websockets.asyncio.client import connect
from websockets.asyncio.server import serve
from websockets.exceptions import InvalidStatus

from opendive import server


def test_the_handshake_needs_the_token(monkeypatch):
    monkeypatch.setenv("OPENDIVE_SESSION_TOKEN", "c")
    monkeypatch.setenv("OPENDIVE_BRAIN_TOKEN", "b")

    async def handler(ws):
        await ws.wait_closed()

    async def run():
        hooks = {"process_request": server._require_token, "process_response": server._prove}
        async with serve(handler, "127.0.0.1", 0, **hooks) as s:
            url = f"ws://127.0.0.1:{s.sockets[0].getsockname()[1]}/v1/session"
            for headers in ({}, {"Authorization": "Bearer x"}):
                with pytest.raises(InvalidStatus):
                    async with connect(url, additional_headers=headers, proxy=None):
                        pass
            async with connect(url, additional_headers={"Authorization": "Bearer c"}, proxy=None) as ws:
                assert ws.response.headers["X-OpenDive-Brain"] == "b"

    asyncio.run(run())


def test_a_lan_host_is_refused_without_the_token(monkeypatch, capsys):
    import argparse

    from opendive import cli

    monkeypatch.delenv("OPENDIVE_SESSION_TOKEN", raising=False)
    assert cli.cmd_serve(argparse.Namespace(host="0.0.0.0", port=8765)) == 2
    assert "OPENDIVE_SESSION_TOKEN" in capsys.readouterr().err
