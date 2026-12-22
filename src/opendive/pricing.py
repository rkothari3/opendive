"""One price table and the meter that every paid model call reports to.

USD per 1M tokens, paid standard tier. A model that is not listed has an
unknown cost: `None`, never zero.

Sources (Gemini and OpenAI checked 2026-12-15, Anthropic as of 2026-11-03):
  https://ai.google.dev/gemini-api/docs/pricing
  https://developers.openai.com/api/docs/pricing
  https://platform.claude.com/docs/en/about-claude/pricing
"""

from __future__ import annotations

import datetime
import math
import os
from typing import Any, Callable


def _text(input_: float, output: float, cached: float | None = None, write: float | None = None) -> dict[str, float]:
    p = dict(in_text=input_, in_audio=input_, in_image=input_, out_text=output, out_audio=output)
    if cached is not None:
        p["cached"] = cached
    if write is not None:
        p["write"] = write
    return p


def _live(in_text, in_audio, in_image, out_text, out_audio) -> dict[str, float]:
    return dict(in_text=in_text, in_audio=in_audio, in_image=in_image, out_text=out_text, out_audio=out_audio)


PRICES: dict[str, dict[str, float]] = {
    "gemini-4-live": _live(0.75, 3.00, 1.00, 4.50, 12.00),
    "gemini-3.8-live": _live(0.75, 3.00, 1.00, 4.50, 12.00),
    "gpt-realtime-2.1": _live(4.00, 32.00, 5.00, 24.00, 64.00),
    "gpt-realtime-2.1-mini": _live(0.60, 10.00, 0.80, 2.40, 20.00),
    "qwen3.8-omni-flash-realtime": _live(0.23, 0.93, 0.23, 0.70, 1.87),
    "gemini-3.8-flash": _text(0.75, 3.75, cached=0.075),
    "gemini-3.5-flash-lite": _text(0.30, 2.50, cached=0.03),
    "gemini-3.1-flash-lite": {**_text(0.25, 1.50, cached=0.025), "in_audio": 0.50},
    "gpt-6.3-astra": _text(8.00, 40.00, cached=0.40, write=10.00),
    "gpt-6.2-sol": _text(2.00, 10.00, cached=0.10, write=2.50),
    "gpt-6.1-terra": _text(1.00, 5.00, cached=0.05, write=1.25),
    "gpt-6-luna": _text(0.10, 0.50, cached=0.01, write=0.125),
    "claude-fable-5-2": _text(8.00, 40.00, cached=0.20, write=10.00),
    "claude-opus-5-5": _text(4.00, 20.00, cached=0.20, write=5.00),
    "claude-sonnet-5-5": _text(2.00, 10.00, cached=0.10, write=2.50),
    "claude-haiku-5-5": _text(0.10, 0.50, cached=0.01, write=0.125),
    "claude-haiku-4-5": _text(1.00, 5.00, cached=0.10, write=1.25),
}
DECISIONS_PER_M_INPUT = 0.10
STT_PER_MIN = {"gpt-4o-mini-transcribe": 0.003, "gpt-4o-transcribe": 0.006, "gpt-transcribe": 0.0045}

_LIST_PRICE_VENDORS = {"openai", "openai-realtime", "anthropic", "gemini", "gemini-live", "qwen", "qwen-realtime"}


def price(name: str) -> dict[str, float] | None:
    """Rates for "vendor:model" or a bare model id, None when unknown."""
    vendor, sep, model = name.partition(":")
    if not sep:
        vendor, model = "", name
    if vendor and vendor not in _LIST_PRICE_VENDORS:
        return None
    p = PRICES.get(model)
    if p and model == "gemini-3.8-flash" and datetime.date.today() >= datetime.date(2027, 1, 1):
        p = {k: v * 2 for k, v in p.items()}
    return p


def cost(name: str, input_tokens: int | None, output_tokens: int | None, cached: int = 0, write: int = 0):
    """USD for one text call. `input_tokens` includes cached and cache-write tokens."""
    p = price(name)
    if p is None or (input_tokens is None and output_tokens is None):
        return None
    uncached = max(0, (input_tokens or 0) - cached - write)
    return (
        uncached * p["in_text"]
        + cached * p.get("cached", p["in_text"])
        + write * p.get("write", p["in_text"])
        + (output_tokens or 0) * p["out_text"]
    ) / 1e6


OVER_BUDGET = "You reached your spending limit. Raise it in Settings > Models to go on."


class OverBudget(RuntimeError):
    """The spending limit is used up, so no model was called."""


def _budget(text: str) -> float | None:
    """A limit that cannot be read must not become "no limit"."""
    if not text.strip():
        return None
    value = float(text)
    if not (math.isfinite(value) and value > 0):
        raise ValueError("OPENDIVE_BUDGET_USD has to be more than 0")
    return value


class UsageMeter:
    """Spend of one session, per task. Calls `on_update` listeners with the
    fields of the `usage.updated` event."""

    def __init__(self, budget_usd: float | None = None):
        self.budget_usd = budget_usd
        self.approved_usd = 0.0
        self.task_id: int | None = None
        self.session_cost_usd = 0.0
        self.priced = False
        self.task_cost_usd: dict[int | None, float] = {}
        self._listeners: list[Callable[[dict[str, Any]], None]] = []

    def on_update(self, fn: Callable[[dict[str, Any]], None]) -> Callable[[], None]:
        """Subscribe; returns the unsubscribe."""
        self._listeners.append(fn)

        def unsubscribe() -> None:
            if fn in self._listeners:
                self._listeners.remove(fn)

        return unsubscribe

    def over_budget(self) -> bool:
        """Ask before the next model call. Unknown costs cannot count."""
        return self.budget_usd is not None and self.session_cost_usd - self.approved_usd >= self.budget_usd

    def allow_more(self) -> None:
        """The user said go on: the next question comes a whole limit later."""
        self.approved_usd = self.session_cost_usd

    def check(self) -> None:
        """Raise before a model call that would go past the limit."""
        if self.over_budget():
            raise OverBudget(OVER_BUDGET)

    def record(
        self,
        name: str,
        *,
        input_tokens: int | None = None,
        output_tokens: int | None = None,
        cached_tokens: int | None = None,
        cache_write_tokens: int | None = None,
        cost_usd: float | None = None,
    ) -> dict[str, Any]:
        if cost_usd is None:
            cost_usd = cost(name, input_tokens, output_tokens, cached_tokens or 0, cache_write_tokens or 0)
        if cost_usd is not None:
            self.session_cost_usd += cost_usd
            self.priced = True
            self.task_cost_usd[self.task_id] = self.task_cost_usd.get(self.task_id, 0.0) + cost_usd
        provider, sep, model = name.partition(":")
        event = {
            "task_id": self.task_id,
            "provider": provider if sep else "",
            "model": model if sep else name,
            "input_tokens": input_tokens,
            "cached_tokens": cached_tokens,
            "output_tokens": output_tokens,
            "cost_usd": cost_usd,
            "session_cost_usd": round(self.session_cost_usd, 6) if self.priced else None,
        }
        for fn in list(self._listeners):
            fn(event)
        return event

    def record_timing(self, provider: Any) -> None:
        """Record a provider's last `StreamTiming` (no-op when it saw no usage)."""
        timing = getattr(provider, "timing", None)
        if timing is None:
            return
        fields = {
            k: getattr(timing, k, None)
            for k in ("input_tokens", "output_tokens", "cached_tokens", "cache_write_tokens", "cost_usd")
        }
        if any(v is not None for v in fields.values()):
            self.record(provider.name, **fields)


METER = UsageMeter(_budget(os.environ.get("OPENDIVE_BUDGET_USD", "")))
