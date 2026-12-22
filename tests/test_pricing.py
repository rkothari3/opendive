"""Usage parsing per provider from recorded stream events, the price table and the meter."""

import asyncio
import itertools
import json
import os
import subprocess
import sys
from contextlib import suppress

import httpx
import pytest

from opendive import pricing
from opendive.audio import stt
from opendive.decide import openai_decisions
from opendive.decide.base import Question
from opendive.clock import SessionClock
from opendive.config import Config
from opendive.decide.structured import StructuredDecider
from opendive.live.resolve import ProviderGrounder
from opendive.providers import anthropic, gemini, openai_compatible, openai_responses, openrouter, vercel
from opendive.providers.base import Message, StreamTiming
from opendive.telemetry import Telemetry, read_run
from opendive.types import Frame

from test_brain import make

CHAT = [
    {"choices": [{"delta": {"content": "done"}}]},
    {
        "choices": [],
        "usage": {
            "prompt_tokens": 1000,
            "completion_tokens": 50,
            "prompt_tokens_details": {"cached_tokens": 800},
        },
    },
]


def run(provider, module, events, monkeypatch):
    async def sse(*_a, **_k):
        for ev in events:
            yield ev

    monkeypatch.setattr(module, "sse_json", sse)

    async def drain():
        async for _ in provider.stream([Message("user", "hi")]):
            pass

    asyncio.run(drain())
    t = provider.timing
    return t.input_tokens, t.cached_tokens, t.cache_write_tokens, t.output_tokens, t.cost_usd


def test_anthropic_usage(monkeypatch):
    p = anthropic.AnthropicProvider("claude-sonnet-5-5", "k", "http://x")
    events = [
        {
            "type": "message_start",
            "message": {
                "usage": {"input_tokens": 10, "cache_read_input_tokens": 900, "cache_creation_input_tokens": 90}
            },
        },
        {"type": "message_delta", "usage": {"output_tokens": 40}},
        {"type": "message_stop"},
    ]
    assert run(p, anthropic, events, monkeypatch) == (1000, 900, 90, 40, None)
    expected = (10 * 2.00 + 900 * 0.10 + 90 * 2.50 + 40 * 10.00) / 1e6
    assert pricing.cost(p.name, 1000, 40, 900, 90) == pytest.approx(expected)


def test_gemini_usage_counts_thinking(monkeypatch):
    p = gemini.GeminiProvider("gemini-3.5-flash-lite", "k", "http://x")
    usage = {
        "promptTokenCount": 1000,
        "cachedContentTokenCount": 600,
        "candidatesTokenCount": 20,
        "thoughtsTokenCount": 80,
    }
    events = [{"candidates": [{"content": {"parts": [{"text": "done"}]}}], "usageMetadata": usage}]
    assert run(p, gemini, events, monkeypatch) == (1000, 600, None, 100, None)


@pytest.mark.parametrize(
    "module,provider",
    [
        (openai_compatible, openai_compatible.OpenAICompatibleProvider("m", "k", "http://x", vendor="openai")),
        (vercel, vercel.VercelProvider("google/m", "k", "http://x")),
    ],
)
def test_chat_usage(module, provider, monkeypatch):
    assert run(provider, module, CHAT, monkeypatch) == (1000, 800, None, 50, None)


def test_openrouter_reports_cost(monkeypatch):
    p = openrouter.OpenRouterProvider("google/m", "k", "http://x")
    events = [{"usage": {"prompt_tokens": 5, "completion_tokens": 1, "cost": 0.0012}}]
    assert run(p, openai_compatible, events, monkeypatch)[-1] == 0.0012


def test_deepseek_cache_hits(monkeypatch):
    p = openai_compatible.OpenAICompatibleProvider("deepseek-x", "k", "http://x", vendor="deepseek")
    events = [{"usage": {"prompt_tokens": 9, "completion_tokens": 1, "prompt_cache_hit_tokens": 7}}]
    assert run(p, openai_compatible, events, monkeypatch)[1] == 7


def test_unknown_model_cost_is_none_not_zero():
    assert pricing.cost("openai:some-new-model", 10, 10) is None
    assert pricing.cost("chatgpt:gpt-6.1-terra", 10, 10) is None
    assert pricing.cost("openai:gpt-6-luna", None, None) is None


def test_meter_budget_and_telemetry(tmp_path, monkeypatch):
    monkeypatch.setattr(pricing.METER, "session_cost_usd", 0.0)
    monkeypatch.setattr(pricing.METER, "budget_usd", 0.001)
    monkeypatch.setattr(pricing.METER, "task_id", 7)
    tele = Telemetry(tmp_path, SessionClock())
    assert not pricing.METER.over_budget()
    pricing.METER.record("openai:gpt-6-luna", input_tokens=20_000, output_tokens=0)
    pricing.METER.record("ollama:qwen", input_tokens=5, output_tokens=5)
    assert pricing.METER.over_budget()
    tele.close()
    pricing.METER.record("openai:gpt-6-luna", input_tokens=1)
    first, second = [e for e in read_run(tele.path) if e["type"] == "usage"]
    assert (first["task_id"], first["provider"], first["model"]) == (7, "openai", "gpt-6-luna")
    assert first["cost_usd"] == pytest.approx(0.002) and second["cost_usd"] is None


def test_replay_prints_cost(tmp_path, capsys):
    from opendive.cli import main

    path = tmp_path / "r.jsonl"
    rows = [
        {"t": 1, "type": "usage", "task_id": 1, "cost_usd": 0.5},
        {"t": 2, "type": "usage", "task_id": 1, "cost_usd": None},
    ]
    path.write_text("".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8")
    assert main(["replay", str(path)]) == 0
    out = capsys.readouterr().out
    assert "cost task 1: $0.500000 + 1 calls with no known price" in out
    assert "cost session: $0.500000" in out


def test_openai_responses_usage(monkeypatch):
    done = {
        "type": "response.completed",
        "response": {"usage": {"input_tokens": 100, "output_tokens": 9, "input_tokens_details": {"cached_tokens": 64}}},
    }

    body = f"data: {json.dumps(done)}\n\n"
    real = httpx.AsyncClient
    transport = httpx.MockTransport(lambda _: httpx.Response(200, text=body))
    monkeypatch.setattr(openai_responses.httpx, "AsyncClient", lambda **_: real(transport=transport))

    async def drain():
        p = openai_responses.OpenAIResponses("gpt-6-luna", api_key="k", base_url="https://example.invalid")
        async for _ in p.stream([Message("user", "hi")]):
            pass
        return p.timing

    t = asyncio.run(drain())
    assert (t.input_tokens, t.cached_tokens, t.output_tokens) == (100, 64, 9)


def test_decider_and_transcription_spend_count(monkeypatch):
    seen = []
    unsubscribe = pricing.METER.on_update(seen.append)

    def reply(request):
        if request.url.path.endswith("/decisions"):
            return httpx.Response(200, json={"usage": {"input_tokens": 1000}, "answers": []})
        return httpx.Response(200, json={"text": "hi"})

    async def calls():
        async with httpx.AsyncClient(transport=httpx.MockTransport(reply)) as client:
            monkeypatch.setattr(openai_decisions, "client", lambda *_: client)
            monkeypatch.setattr(openai_decisions, "answers", lambda *_: [])
            monkeypatch.setattr(stt, "client", lambda *_: client)
            decider = openai_decisions.OpenAIDecisions(api_key="k", base_url="https://example.invalid")
            await decider.decide([Question("q", "predicate", "?")])
            voice = stt.OpenAITranscription("gpt-4o-mini-transcribe", "k", "https://example.invalid")
            await voice.transcribe(b"\0" * 2 * 16000 * 60, 16000)

    try:
        asyncio.run(calls())
    finally:
        unsubscribe()
    assert [e["cost_usd"] for e in seen] == [pytest.approx(0.0001), pytest.approx(0.003)]


def test_disabled_telemetry_closes():
    Telemetry("unused", SessionClock(), enabled=False).close()


PREFIX = """
import json
from opendive.brain.prompt import system_prompt
from opendive.live.agent import TOOLS
from opendive.providers.anthropic import build_payload
from opendive.providers.base import Message
system = system_prompt("pixels", {kwargs})
body = build_payload("claude-sonnet-5-5", [Message("system", system), Message("user", "x")], [], 10)
print(json.dumps([body["system"], [repr(t) for t in TOOLS]]))
"""


def test_cached_prefix_is_byte_stable_across_processes():
    def build(seed):
        env = {**os.environ, "PYTHONHASHSEED": seed}
        return subprocess.check_output([sys.executable, "-c", PREFIX.format(kwargs="elements=True")], env=env)

    first = build("1")
    assert b'"cache_control": {"type": "ephemeral"}' in first
    assert first == build("2")


def test_the_session_sends_usage_and_stops_at_the_limit(monkeypatch):
    from types import SimpleNamespace

    from opendive.config import Config
    from opendive.server.session import Session

    meter = pricing.METER
    for name, value in dict(session_cost_usd=0.0, priced=False, budget_usd=0.001, task_id=None).items():
        monkeypatch.setattr(meter, name, value)
    sent = []

    async def keep(text):
        sent.append(json.loads(text))

    async def go():
        s = Session(Config(provider="fake", decider="fake", stt="fake:search"), ws=SimpleNamespace(send=keep))
        s.mode = "dry-run"
        await s.create({"client": "t", "modes": ["dry-run"], "displays": [{"id": 1, "width": 10, "height": 10}]})
        meter.record("ollama:qwen", input_tokens=5, output_tokens=5)
        await asyncio.to_thread(meter.record, "openai:gpt-6-luna", input_tokens=20_000, output_tokens=0)
        await asyncio.sleep(0.05)
        with pytest.raises(pricing.OverBudget, match="spending limit"):
            await s.start("write hello", user=True)
        await s.close()

    asyncio.run(go())
    unknown, priced = [m["data"] for m in sent if m["type"] == "usage.updated"]
    assert unknown["cost_usd"] is None and unknown["session_cost_usd"] is None
    assert priced["session_cost_usd"] == pytest.approx(0.002)
    with pytest.raises(pricing.OverBudget):
        meter.check()


@pytest.mark.parametrize("text", ["0", "-1", "nan", "lots"])
def test_a_limit_that_cannot_be_read_is_not_no_limit(text):
    with pytest.raises(ValueError):
        pricing._budget(text)


def test_live_api_thinking_is_billed_as_output():
    t = StreamTiming()
    t.read_gemini_usage({"promptTokenCount": 10, "responseTokenCount": 5, "thoughtsTokenCount": 7})
    assert (t.input_tokens, t.output_tokens) == (10, 12)


class Billed:
    """A provider whose n-th call reports n million input tokens, then waits."""

    name = "openai:gpt-6-luna"
    supports_images, supports_audio_in = True, False

    def __init__(self, hang=False):
        self.hang, self.timing = hang, StreamTiming()
        self.sizes = itertools.count(1)

    async def stream(self, messages, **_):
        self.timing, size = StreamTiming(), next(self.sizes)
        await asyncio.sleep(0)
        self.timing.input_tokens = size * 1_000_000
        await asyncio.sleep(3600 if self.hang else 0)
        yield '{"answers": [{"name": "q", "type": "predicate", "probability": 1}]}'


def spent(calls):
    seen = []
    unsubscribe = pricing.METER.on_update(seen.append)
    try:
        asyncio.run(calls())
    finally:
        unsubscribe()
    return [e["cost_usd"] for e in seen]


def test_deciders_running_at_once_are_each_billed():
    decider = StructuredDecider(Billed())

    async def calls():
        question = [Question("q", "predicate", "?")]
        await asyncio.gather(decider.decide(question), decider.decide(question))

    assert sorted(spent(calls)) == [pytest.approx(0.1), pytest.approx(0.2)]


@pytest.mark.parametrize("caller", ["decider", "grounder", "planner"])
def test_a_call_that_was_stopped_is_still_billed(caller):
    async def calls():
        provider = Billed(hang=True)
        if caller == "decider":
            call = StructuredDecider(provider).decide([Question("q", "predicate", "?")])
        elif caller == "grounder":
            grounder = ProviderGrounder("fake:", Config())
            grounder.provider = provider
            call = grounder.locate("Save", Frame(b"jpeg", 100, 100, 0.0))
        else:
            brain = make("")[0]
            brain.provider = provider
            call = brain.run("test")
        task = asyncio.ensure_future(call)
        await asyncio.sleep(0.5)
        task.cancel()
        with suppress(asyncio.CancelledError):
            await task

    assert spent(calls) == [pytest.approx(0.1)]
