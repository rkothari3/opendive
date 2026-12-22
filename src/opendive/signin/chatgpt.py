"""Sign in with ChatGPT for open-source, locally run apps.
https://developers.openai.com/siwc/token-sharing-open-source

Tokens live only in Credential Manager. One record is larger than one entry,
so it is split, and a named mutex keeps two processes from spending the same
rotating refresh token."""

from __future__ import annotations

import ctypes
import json
import re
import sys
import time
import uuid
from contextlib import contextmanager
from typing import Callable
from urllib.parse import urlencode

import httpx
import jwt

from .. import wincred
from ..redact import remember_value
from .loopback import Listener, SignInError, pkce

AUTH = "https://auth.openai.com"
RESOURCE = "https://api.openai.com/v1"
SCOPES = "openid profile email offline_access resource.invoke chatgpt.tokens.use.direct"
PLAN_SCOPE = "chatgpt.tokens.use.direct"
AGENT_NAME = "OpenDive"

ENTRY = "SIWC"
HOST_ENTRY = "SIWC_HOST_ID"
MUTEX = "Local\\OpenDive-siwc"
CHUNK = 1200
_REFRESH_EARLY = 120


@contextmanager
def _locked():
    """One reader-or-writer across processes."""
    if sys.platform != "win32":
        yield
        return
    k32 = ctypes.WinDLL("kernel32", use_last_error=True)
    k32.CreateMutexW.restype = ctypes.c_void_p
    k32.CreateMutexW.argtypes = [ctypes.c_void_p, ctypes.c_int, ctypes.c_wchar_p]
    for fn in (k32.ReleaseMutex, k32.CloseHandle):
        fn.argtypes = [ctypes.c_void_p]
    k32.WaitForSingleObject.argtypes = [ctypes.c_void_p, ctypes.c_uint32]
    handle = k32.CreateMutexW(None, False, MUTEX)
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        if k32.WaitForSingleObject(handle, 90_000) not in (0, 0x80):
            raise SignInError("Another OpenDive is busy with the sign-in. Try again.")
        try:
            yield
        finally:
            k32.ReleaseMutex(handle)
    finally:
        k32.CloseHandle(handle)


def _head() -> tuple[str, int] | None:
    head = wincred.read(ENTRY)
    if not head:
        return None
    generation, _, count = head.partition(":")
    return (generation, int(count)) if count.isdigit() else None


def _load() -> dict | None:
    head = _head()
    if not head:
        return None
    parts = [wincred.read(f"{ENTRY}.{head[0]}.{i}") for i in range(head[1])]
    try:
        record = json.loads("".join(parts))
    except (TypeError, ValueError):
        return None
    return record if isinstance(record, dict) else None


def _drop(head: tuple[str, int] | None) -> None:
    for i in range(head[1] if head else 0):
        wincred.delete(f"{ENTRY}.{head[0]}.{i}")


def _save(record: dict) -> None:
    """New parts first, then the head, so a crash leaves the old record whole."""
    old, generation = _head(), uuid.uuid4().hex[:8]
    text = json.dumps(record)
    parts = [text[i : i + CHUNK] for i in range(0, len(text), CHUNK)]
    try:
        for i, part in enumerate(parts):
            wincred.write(f"{ENTRY}.{generation}.{i}", part)
        wincred.write(ENTRY, f"{generation}:{len(parts)}")
    except BaseException:
        _drop((generation, len(parts)))
        raise
    _drop(old)


def _clear() -> None:
    head = _head()
    wincred.delete(ENTRY)
    _drop(head)


def _host_id() -> str:
    value = wincred.read(HOST_ENTRY)
    if not value:
        value = f"urn:uuid:{uuid.uuid4()}"
        wincred.write(HOST_ENTRY, value)
    return value


def _http(method: str, url: str, **kw) -> httpx.Response:
    try:
        return httpx.request(method, url, timeout=30, **kw)
    except httpx.HTTPError as exc:
        raise SignInError(f"Could not reach OpenAI ({type(exc).__name__}).") from None


def _oauth_error(response: httpx.Response) -> str:
    """The OAuth error code only: a reply body may echo what we sent."""
    try:
        code = response.json()["error"]
    except (ValueError, KeyError, TypeError):
        code = ""
    return code if isinstance(code, str) and re.fullmatch(r"[a-z_]{1,64}", code) else ""


def _discovery() -> dict:
    response = _http("GET", f"{AUTH}/.well-known/openid-configuration")
    data = response.json() if response.status_code == 200 else {}
    for name in ("jwks_uri", "revocation_endpoint"):
        if not str(data.get(name, "")).startswith(AUTH + "/"):
            raise SignInError("OpenAI's sign-in settings could not be checked.")
    return data


def _verify_id_token(token: str, client_id: str, nonce: str) -> str:
    """The verified `sub`."""
    settings = _discovery()
    keys = _http("GET", settings["jwks_uri"])
    try:
        kid = jwt.get_unverified_header(token).get("kid")
        key = next(k for k in jwt.PyJWKSet.from_dict(keys.json()).keys if k.key_id == kid)
        claims = jwt.decode(
            token,
            key.key,
            algorithms=["RS256", "ES256"],
            audience=client_id,
            issuer=settings.get("issuer", AUTH),
            options={"require": ["exp", "iss", "aud", "sub"]},
            leeway=60,
        )
        if claims.get("nonce") != nonce or settings.get("issuer", AUTH) != AUTH:
            raise ValueError
        return str(claims["sub"])
    except (jwt.PyJWTError, ValueError, KeyError, StopIteration):
        raise SignInError("OpenAI's identity token did not check out. Nothing was saved.") from None


def _tokens(data: dict) -> dict:
    """The fields to keep from a token response."""
    try:
        out = {
            "access_token": str(data["access_token"]),
            "refresh_token": str(data["refresh_token"]),
            "expires_at": time.time() + float(data.get("expires_in", 3600)),
        }
    except (KeyError, TypeError, ValueError):
        raise SignInError("OpenAI's reply was missing a token. Nothing was saved.") from None
    if data.get("id_token"):
        out["id_token"] = str(data["id_token"])
    return out


def login(open_browser: Callable[[str], object], timeout: float | None = None) -> None:
    with _locked():
        saved = _load() or {}
        host = _host_id()
    verifier, challenge = pkce()
    with Listener("/auth/callback") as listener:
        nonce = uuid.uuid4().hex + uuid.uuid4().hex
        redirect = f"http://127.0.0.1:{listener.port}{listener.path}"
        params = {
            "client_id": saved.get("client_id") or "dynamic_agent_client",
            "ext_agent_host_id": host,
            "response_type": "code",
            "redirect_uri": redirect,
            "scope": SCOPES,
            "resource": RESOURCE,
            "state": listener.state,
            "nonce": nonce,
            "code_challenge_method": "S256",
            "code_challenge": challenge,
        }
        if not saved:
            params["agent_name_hint"] = AGENT_NAME
        elif saved.get("id_token"):
            params["id_token_hint"] = saved["id_token"]
        open_browser(f"{AUTH}/api/accounts/authorize?{urlencode(params)}")
        answer = listener.wait(timeout)
    if answer.get("error") or not answer.get("code"):
        raise SignInError("ChatGPT sign-in was not approved. Nothing was saved.")
    client_id = answer.get("client_id") or saved.get("client_id")
    if not client_id or client_id == "dynamic_agent_client" or saved.get("client_id", client_id) != client_id:
        raise SignInError("ChatGPT did not register this app. Run `opendive logout chatgpt`, then sign in again.")
    response = _http(
        "POST",
        f"{AUTH}/api/accounts/oauth/token",
        data={
            "grant_type": "authorization_code",
            "client_id": client_id,
            "code": answer["code"],
            "code_verifier": verifier,
            "redirect_uri": redirect,
            "resource": RESOURCE,
        },
    )
    if response.status_code != 200:
        raise SignInError(f"ChatGPT sign-in failed ({response.status_code} {_oauth_error(response)}).")
    data = response.json()
    record = _tokens(data)
    sub = _verify_id_token(record.get("id_token", ""), client_id, nonce)
    if PLAN_SCOPE not in str(data.get("scope", "")).split():
        raise SignInError("ChatGPT plan use was not allowed for OpenDive. Sign in again and allow it.")
    if saved.get("sub", sub) != sub:
        raise SignInError("That is a different ChatGPT account. Run `opendive logout chatgpt` first.")
    with _locked():
        _save({**record, "client_id": client_id, "sub": sub})


def signed_in() -> bool:
    with _locked():
        return bool((_load() or {}).get("refresh_token"))


def access_token() -> str:
    """A token good for at least two minutes, refreshed under the lock."""
    with _locked():
        record = _load()
        if not record or not record.get("refresh_token"):
            raise SignInError("Not signed in to ChatGPT. Run `opendive login chatgpt`.")
        if record.get("expires_at", 0) - time.time() < _REFRESH_EARLY:
            response = _http(
                "POST",
                f"{AUTH}/api/accounts/oauth/token",
                data={
                    "grant_type": "refresh_token",
                    "client_id": record["client_id"],
                    "refresh_token": record["refresh_token"],
                    "resource": RESOURCE,
                },
            )
            if response.status_code != 200:
                code = _oauth_error(response)
                if response.status_code < 500 and code == "invalid_grant":
                    _clear()
                    raise SignInError("Your ChatGPT sign-in ended. Run `opendive login chatgpt`.")
                raise SignInError(f"Could not renew the ChatGPT sign-in ({response.status_code} {code}). Try again.")
            record.update(_tokens(response.json()))
            _save(record)
        remember_value(record["access_token"])
        return record["access_token"]


def logout() -> str:
    with _locked():
        record = _load()
        if not record:
            _clear()
            return "Not signed in to ChatGPT."
        revoked = False
        for attempt in range(3):
            try:
                response = _http(
                    "POST",
                    _discovery()["revocation_endpoint"],
                    data={
                        "token": record["refresh_token"],
                        "token_type_hint": "refresh_token",
                        "client_id": record["client_id"],
                    },
                )
                revoked = response.status_code == 200
                if response.status_code < 500:
                    break
            except (SignInError, ValueError, KeyError):
                pass
            time.sleep(attempt)
        _clear()
    if revoked:
        return "Signed out of ChatGPT."
    return (
        "Signed out on this PC, but OpenAI did not confirm it. Disconnect OpenDive in ChatGPT Settings to be sure."
    )
