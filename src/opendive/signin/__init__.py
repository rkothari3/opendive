"""Sign in to a model account. The command line and the Windows app both call
`login`, `logout` and `status`."""

from __future__ import annotations

import webbrowser
from typing import Callable
from urllib.parse import urlencode

import httpx

from .. import wincred
from . import chatgpt
from .loopback import Listener, SignInError, pkce

PROVIDERS = ("openrouter", "chatgpt")
OPENROUTER = "https://openrouter.ai"
OPENROUTER_ENTRY = "OPENROUTER_API_KEY"

__all__ = ["PROVIDERS", "SignInError", "login", "logout", "status"]


def _openrouter_login(open_browser: Callable[[str], object], timeout: float | None) -> None:
    verifier, challenge = pkce()
    with Listener("/callback") as listener:
        query = {
            "callback_url": f"http://localhost:{listener.port}{listener.path}",
            "code_challenge": challenge,
            "code_challenge_method": "S256",
            "state": listener.state,
            "key_label": "OpenDive",
        }
        open_browser(f"{OPENROUTER}/auth?{urlencode(query)}")
        code = listener.wait(timeout).get("code")
    if not code:
        raise SignInError("OpenRouter sign-in was not approved. Nothing was saved.")
    try:
        response = httpx.post(
            f"{OPENROUTER}/api/v1/auth/keys",
            json={"code": code, "code_verifier": verifier, "code_challenge_method": "S256"},
            timeout=30,
        )
        key = response.json()["key"] if response.status_code == 200 else None
    except (httpx.HTTPError, ValueError, KeyError, TypeError):
        raise SignInError("Could not get a key from OpenRouter. Nothing was saved.") from None
    if not isinstance(key, str) or not key:
        raise SignInError(f"OpenRouter refused the sign-in ({response.status_code}). Nothing was saved.")
    wincred.write(OPENROUTER_ENTRY, key)


def _check(provider: str) -> None:
    if provider not in PROVIDERS:
        raise ValueError(f"sign-in is for {' or '.join(PROVIDERS)}, not {provider!r}")


def login(provider: str, open_browser: Callable[[str], object] = webbrowser.open, timeout: float | None = None) -> str:
    """Blocks until the browser comes back (five minutes at most). Returns words
    to show; raises SignInError or OSError."""
    _check(provider)
    wincred._advapi()
    if provider == "openrouter":
        _openrouter_login(open_browser, timeout)
        return "Signed in to OpenRouter."
    chatgpt.login(open_browser, timeout)
    return "Signed in with ChatGPT."


def logout(provider: str) -> str:
    _check(provider)
    if provider == "chatgpt":
        return chatgpt.logout()
    if not wincred.delete(OPENROUTER_ENTRY):
        return "Not signed in to OpenRouter."
    return "Removed the OpenRouter key from this PC. To cancel it, delete it at https://openrouter.ai/keys."


def status(provider: str | None = None) -> dict[str, bool]:
    """{provider: signed in}. Reads Credential Manager only; no network."""
    names = PROVIDERS if provider is None else (provider,)
    for name in names:
        _check(name)
    return {
        name: chatgpt.signed_in() if name == "chatgpt" else wincred.read(OPENROUTER_ENTRY) is not None for name in names
    }
