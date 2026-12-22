"""Provider contract shared by every model adapter.

A provider streams plain text. The brain parses complete command lines out of
that text while the model is still writing, so adapters must yield text
deltas as soon as they arrive and never buffer the whole reply.

Adapter conventions (all providers, including the OpenAI ones):

- Module exposes `create(model: str, config) -> Provider`. `config` is an
  `opendive.config.Config`; use `config.api_key(vendor)` and
  `config.base_url(vendor)` instead of reading env vars directly.
- Set `self.timing` (a `StreamTiming`) at the start of every `stream()` call so
  the brain can split transport time from inference time. Optional: the brain
  falls back to first-token time if it is missing.
- Use httpx directly. No vendor SDKs.
- Never log or raise with the API key in the message.
"""

from __future__ import annotations

import time
from dataclasses import dataclass, field
from typing import AsyncIterator, Protocol, Sequence, runtime_checkable

from ..types import Frame, Message, ToolSpec

__all__ = [
    "Frame",
    "Message",
    "ToolSpec",
    "Provider",
    "StreamTiming",
    "ProviderError",
]


class ProviderError(RuntimeError):
    """Raised for HTTP or protocol errors. The message is scrubbed of
    configured keys and token shapes (`opendive.redact`) as a backstop;
    adapters should still never put a key in it."""

    def __init__(self, *args: object) -> None:
        from ..redact import redact

        super().__init__(*(redact(a) if isinstance(a, str) else a for a in args))


@dataclass
class StreamTiming:
    """Wall-clock marks (time.monotonic seconds) for one streamed request."""

    request_start: float = field(default_factory=time.monotonic)
    headers_at: float | None = None
    first_token_at: float | None = None
    done_at: float | None = None
    input_tokens: int | None = None
    output_tokens: int | None = None
    cached_tokens: int | None = None
    cache_write_tokens: int | None = None
    cost_usd: float | None = None

    def read_gemini_usage(self, usage) -> None:
        """Gemini `usageMetadata`, REST or Live (which says `responseTokenCount`).
        Thinking is billed as output but counted apart."""
        if usage.get("promptTokenCount") is not None:
            self.input_tokens = usage["promptTokenCount"]
        if usage.get("cachedContentTokenCount") is not None:
            self.cached_tokens = usage["cachedContentTokenCount"]
        out, thoughts = usage.get("candidatesTokenCount"), usage.get("thoughtsTokenCount")
        if out is None:
            out = usage.get("responseTokenCount")
        if out is not None or thoughts is not None:
            self.output_tokens = (out or 0) + (thoughts or 0)

    def read_chat_usage(self, usage: dict) -> None:
        """Chat Completions `usage` (OpenAI-compatible, OpenRouter, Vercel, DeepSeek)."""
        details = usage.get("prompt_tokens_details") or {}
        self.input_tokens = usage.get("prompt_tokens")
        self.output_tokens = usage.get("completion_tokens")
        self.cached_tokens = details.get("cached_tokens", usage.get("prompt_cache_hit_tokens"))
        self.cache_write_tokens = details.get("cache_write_tokens")
        if isinstance(usage.get("cost"), (int, float)):
            self.cost_usd = usage["cost"]

    def mark_headers(self) -> None:
        if self.headers_at is None:
            self.headers_at = time.monotonic()

    def mark_token(self) -> None:
        if self.first_token_at is None:
            self.first_token_at = time.monotonic()

    def mark_done(self) -> None:
        self.done_at = time.monotonic()


@runtime_checkable
class Provider(Protocol):
    name: str
    supports_images: bool
    supports_audio_in: bool

    def stream(
        self,
        messages: list[Message],
        *,
        images: Sequence[Frame] = (),
        tools: Sequence[ToolSpec] = (),
        max_tokens: int = 800,
    ) -> AsyncIterator[str]:
        """Yield text deltas. Implemented as `async def ... yield`."""
        ...
