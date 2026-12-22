"""`chatgpt-plan:` the Responses API on the user's ChatGPT plan, with the token
from Sign in with ChatGPT. No Codex install needed (`chatgpt:` is that route)."""

from __future__ import annotations

import asyncio

from ..signin import SignInError, chatgpt
from .base import ProviderError
from .openai_responses import OpenAIResponses, inputs


class ChatGPTPlan(OpenAIResponses):
    def __init__(self, model="gpt-6.1-sol"):
        super().__init__(model)
        self.name = f"chatgpt-plan:{model}"

    async def _bearer(self) -> str:
        try:
            return await asyncio.to_thread(chatgpt.access_token)
        except (SignInError, OSError) as exc:
            raise ProviderError(str(exc)) from None

    def _body(self, messages, images, tools, max_tokens) -> dict:
        if tools:
            raise ProviderError("the ChatGPT plan does not take this kind of tool call")
        body = {
            "model": self.model,
            "input": inputs([m for m in messages if m.role != "system"], images),
            "stream": True,
            "store": False,
        }
        if system := "\n\n".join(m.content for m in messages if m.role == "system"):
            body["instructions"] = system
        return body


def create(model, config):
    return ChatGPTPlan(model)
