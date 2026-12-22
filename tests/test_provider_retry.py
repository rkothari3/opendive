import asyncio

import httpx
import pytest

from opendive.providers import _http


def run(monkeypatch, handler):
    waits: list[float] = []

    async def fake_sleep(s):
        waits.append(s)

    monkeypatch.setattr(_http.asyncio, "sleep", fake_sleep)
    calls = []

    def counted(req):
        calls.append(1)
        return handler(len(calls))

    async def go():
        _http._clients["t"] = (asyncio.get_running_loop(), httpx.AsyncClient(transport=httpx.MockTransport(counted)))
        return [e async for e in _http.sse_json("https://x.test/v1", headers={}, payload={}, base_url="t")]

    return go, calls, waits


def ok(body='data: {"a": 1}\n\n'):
    return httpx.Response(200, text=body)


def test_connect_timeout_is_retried_with_short_backoff(monkeypatch):
    def handler(n):
        if n < 3:
            raise httpx.ConnectTimeout("blip")
        return ok()

    go, calls, waits = run(monkeypatch, handler)
    assert asyncio.run(go()) == [{"a": 1}]
    assert len(calls) == 3 and waits == [0.5, 1.5]


def test_connect_errors_give_up_after_two_retries(monkeypatch):
    def handler(n):
        raise httpx.ConnectError("down")

    go, calls, waits = run(monkeypatch, handler)
    with pytest.raises(httpx.ConnectError):
        asyncio.run(go())
    assert len(calls) == 3 and waits == [0.5, 1.5]


def test_a_busy_server_is_still_retried(monkeypatch):
    go, calls, waits = run(monkeypatch, lambda n: httpx.Response(503) if n == 1 else ok())
    assert asyncio.run(go()) == [{"a": 1}]
    assert len(calls) == 2 and waits == [1.0]


def test_nothing_is_retried_once_output_has_started(monkeypatch):
    class Cut(httpx.AsyncByteStream):
        async def __aiter__(self):
            yield b'data: {"a": 1}\n\n'
            raise httpx.ReadTimeout("mid-stream")

    go, calls, waits = run(monkeypatch, lambda n: httpx.Response(200, stream=Cut()))

    async def collect():
        got = []
        with pytest.raises(httpx.ReadTimeout):
            async for e in _http.sse_json("https://x.test/v1", headers={}, payload={}, base_url="t"):
                got.append(e)
        return got

    async def main():
        _http._clients["t"] = (asyncio.get_running_loop(), httpx.AsyncClient(transport=httpx.MockTransport(lambda r: httpx.Response(200, stream=Cut()))))
        return await collect()

    assert asyncio.run(main()) == [{"a": 1}]
    assert waits == []
