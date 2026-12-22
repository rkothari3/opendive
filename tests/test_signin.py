"""Sign-in flows against a fake OpenRouter and OpenAI on 127.0.0.1. No real
account, browser or credential name is used."""

import asyncio
import base64
import hashlib
import json
import sys
import threading
import time
import uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlencode, urlsplit

import httpx
import jwt
import pytest
from cryptography.hazmat.primitives.asymmetric import rsa

from opendive import cli, config, signin, wincred
from opendive.pricing import cost
from opendive.providers import get_provider
from opendive.providers.base import Message
from opendive.signin import chatgpt
from opendive.signin.loopback import Listener

SECRETS = ("sk-or-fake-key", "fake-refresh", "fake-code")
KEY = rsa.generate_private_key(public_exponent=65537, key_size=2048)


def challenge_of(verifier):
    return base64.urlsafe_b64encode(hashlib.sha256(verifier.encode()).digest()).rstrip(b"=").decode()


class Fake:
    """One server for both providers."""

    def __init__(self):
        self.calls, self.challenge, self.nonce, self.refreshes = [], "", "", 0
        self.scope, self.expires_in, self.revoke_status = chatgpt.SCOPES, 3600, 200
        fake = self

        class Handler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def answer(self, status, body, kind="application/json"):
                data = body if isinstance(body, bytes) else json.dumps(body).encode()
                self.send_response(status)
                self.send_header("Content-Type", kind)
                self.send_header("Content-Length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)

            def do_GET(self):
                if self.path == "/.well-known/openid-configuration":
                    ends = {"issuer": fake.url, "jwks_uri": f"{fake.url}/jwks", "revocation_endpoint": f"{fake.url}/revoke"}
                    return self.answer(200, ends)
                jwk = json.loads(jwt.algorithms.RSAAlgorithm.to_jwk(KEY.public_key()))
                self.answer(200, {"keys": [{**jwk, "kid": "k1", "alg": "RS256", "use": "sig"}]})

            def do_POST(self):
                raw = self.rfile.read(int(self.headers["Content-Length"])).decode()
                if "json" in self.headers["Content-Type"]:
                    body = json.loads(raw)
                else:
                    body = {k: v[0] for k, v in parse_qs(raw).items()}
                fake.calls.append((self.path, body, self.headers.get("Authorization")))
                if self.path == "/revoke":
                    return self.answer(fake.revoke_status, b"")
                if self.path == "/v1/responses":
                    done = {"type": "response.completed", "response": {"usage": {"input_tokens": 5, "output_tokens": 2}}}
                    events = [{"type": "response.output_text.delta", "delta": "done"}, done]
                    stream = "".join(f"data: {json.dumps(e)}\n\n" for e in events).encode()
                    return self.answer(200, stream, "text/event-stream")
                if body.get("grant_type") == "refresh_token":
                    time.sleep(0.2)
                    fake.refreshes += 1
                    return self.answer(200, fake.tokens(body["client_id"], fake.refreshes))
                if challenge_of(body["code_verifier"]) != fake.challenge:
                    return self.answer(403, {"error": "invalid_grant"})
                if self.path == "/api/v1/auth/keys":
                    return self.answer(200, {"key": "sk-or-fake-key"})
                self.answer(200, fake.tokens(body["client_id"], 0))

        self.server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
        self.url = f"http://127.0.0.1:{self.server.server_address[1]}"
        threading.Thread(target=self.server.serve_forever, daemon=True).start()

    def tokens(self, client_id, n):
        claims = {"iss": self.url, "aud": client_id, "sub": "user-1", "exp": time.time() + 600, "nonce": self.nonce}
        return {
            "access_token": f"access-{n}-" + "a" * 3000,
            "refresh_token": f"fake-refresh-{n}",
            "id_token": jwt.encode(claims, KEY, algorithm="RS256", headers={"kid": "k1"}),
            "expires_in": self.expires_in,
            "scope": self.scope,
        }

    def browser(self, state=None, **extra):
        """What the real browser would do: approve, then follow the redirect."""

        def open_browser(url):
            q = {k: v[0] for k, v in parse_qs(urlsplit(url).query).items()}
            self.challenge, self.nonce, self.authorize = q["code_challenge"], q.get("nonce", ""), q
            back = q.get("redirect_uri") or q["callback_url"].replace("localhost", "127.0.0.1")
            params = {"code": "fake-code", "state": state or q["state"], **extra}
            threading.Thread(target=httpx.get, args=(f"{back}?{urlencode(params)}",), daemon=True).start()

        return open_browser


@pytest.fixture
def store(monkeypatch):
    """Credential Manager as a dict."""
    entries = {}

    def write(name, value):
        assert 0 < len(value.encode("utf-16-le")) <= wincred.MAX_BYTES
        entries[name] = value

    monkeypatch.setattr(wincred, "read", entries.get)
    monkeypatch.setattr(wincred, "write", write)
    monkeypatch.setattr(wincred, "delete", lambda name: entries.pop(name, None) is not None)
    monkeypatch.setattr(wincred, "_advapi", lambda: None)
    return entries


@pytest.fixture
def fake(monkeypatch, store):
    server = Fake()
    monkeypatch.setattr(signin, "OPENROUTER", server.url)
    monkeypatch.setattr(chatgpt, "AUTH", server.url)
    monkeypatch.setattr(chatgpt, "MUTEX", f"Local\\OpenDive-test-{uuid.uuid4().hex}")
    yield server
    server.server.shutdown()


def test_openrouter_saves_the_key_like_a_pasted_one(fake, store, capsys):
    assert signin.login("openrouter", fake.browser(), timeout=10) == "Signed in to OpenRouter."
    assert store == {"OPENROUTER_API_KEY": "sk-or-fake-key"}
    assert signin.status() == {"openrouter": True, "chatgpt": False}
    assert config.Config().api_key("openrouter") == "sk-or-fake-key"
    assert "keys" in signin.logout("openrouter") and store == {}
    assert not any(s in "".join(capsys.readouterr()) for s in SECRETS)


def test_a_wrong_state_is_refused_and_the_port_closes(fake, store):
    with pytest.raises(signin.SignInError, match="timed out"):
        signin.login("openrouter", fake.browser(state="forged"), timeout=1.5)
    assert store == {} and fake.calls == []
    port = urlsplit(fake.authorize["callback_url"]).port
    with pytest.raises(httpx.TransportError):
        httpx.get(f"http://127.0.0.1:{port}/callback", timeout=2)


def test_the_listener_takes_one_answer_on_loopback_only():
    with Listener("/callback") as listener:
        assert listener._server.server_address[0] == "127.0.0.1"
        statuses = []
        url = f"http://127.0.0.1:{listener.port}/callback?state={listener.state}&code="
        sender = threading.Thread(target=lambda: statuses.append(httpx.get(url + "one").status_code))
        sender.start()
        assert listener.wait(5)["code"] == "one"
        sender.join()
        late = threading.Thread(target=lambda: statuses.append(httpx.get(url + "two").status_code))
        late.start()
        listener._server.handle_request()
        late.join()
        assert statuses == [200, 400] and listener.answer["code"] == "one"


def test_chatgpt_sign_in_refresh_use_and_sign_out(fake, store, monkeypatch, capsys):
    assert signin.login("chatgpt", fake.browser(client_id="oaiapp_test"), timeout=10) == "Signed in with ChatGPT."
    q = fake.authorize
    assert q["client_id"] == "dynamic_agent_client" and q["agent_name_hint"] == "OpenDive"
    assert q["redirect_uri"].startswith("http://127.0.0.1:") and q["ext_agent_host_id"].startswith("urn:uuid:")
    assert len(store) > 4 and signin.status("chatgpt") == {"chatgpt": True}

    monkeypatch.setattr(config, "_keyless_provider", config._keyless_provider)
    assert config._keyless_provider(config.Config())[0] == "chatgpt-plan:gpt-6.1-sol"
    assert cli._key_vendor("chatgpt-plan:gpt-6.1-sol") is None
    assert cost("chatgpt-plan:gpt-6.1-sol", 1000, 1000) is None

    provider = get_provider("chatgpt-plan:gpt-6.1-sol", config.Config())
    provider.base_url = f"{fake.url}/v1"

    async def ask():
        return "".join([c async for c in provider.stream([Message("system", "S"), Message("user", "hi")])])

    assert asyncio.run(ask()) == "done"
    path, body, auth = fake.calls[-1]
    assert auth.startswith("Bearer access-0-") and body["instructions"] == "S"
    assert body["store"] is False and body["stream"] is True and "max_output_tokens" not in body
    assert [m["role"] for m in body["input"]] == ["user"]

    record = chatgpt._load()
    chatgpt._save({**record, "expires_at": time.time() + 10})
    got = []
    threads = [threading.Thread(target=lambda: got.append(chatgpt.access_token())) for _ in range(2)]
    [t.start() for t in threads]
    [t.join() for t in threads]
    if sys.platform == "win32":
        assert fake.refreshes == 1 and got[0] == got[1]

    assert signin.logout("chatgpt") == "Signed out of ChatGPT."
    assert fake.calls[-1][0] == "/revoke" and fake.calls[-1][1]["client_id"] == "oaiapp_test"
    assert list(store) == ["SIWC_HOST_ID"]
    assert not any(s in "".join(capsys.readouterr()) for s in SECRETS)


def test_chatgpt_refuses_without_plan_permission_or_with_a_bad_id_token(fake, store):
    fake.scope = "openid profile email"
    with pytest.raises(signin.SignInError, match="plan use"):
        signin.login("chatgpt", fake.browser(client_id="oaiapp_test"), timeout=10)
    real = fake.browser(client_id="oaiapp_test")
    with pytest.raises(signin.SignInError, match="identity token"):
        signin.login("chatgpt", lambda url: (real(url), setattr(fake, "nonce", "other")), timeout=10)
    assert signin.status("chatgpt") == {"chatgpt": False}


def test_unconfirmed_revocation_still_signs_out_and_says_so(fake, store, monkeypatch):
    signin.login("chatgpt", fake.browser(client_id="oaiapp_test"), timeout=10)
    fake.revoke_status = 500
    monkeypatch.setattr(chatgpt.time, "sleep", lambda s: None)
    assert "did not confirm" in signin.logout("chatgpt")
    assert list(store) == ["SIWC_HOST_ID"]


@pytest.mark.skipif(sys.platform != "win32", reason="Windows Credential Manager")
def test_a_long_record_round_trips_through_real_credential_manager(monkeypatch):
    if wincred.read.__module__ != "opendive.wincred":
        monkeypatch.undo()
    name = f"test-siwc-{uuid.uuid4().hex}"
    monkeypatch.setattr(chatgpt, "ENTRY", name)
    record = {"refresh_token": "fake-" + "r" * 5000}
    try:
        chatgpt._save(record)
        assert chatgpt._load() == record
        chatgpt._save({"refresh_token": "fake-short"})
        assert chatgpt._load() == {"refresh_token": "fake-short"}
    finally:
        chatgpt._clear()
    assert chatgpt._load() is None


def test_login_and_logout_are_commands():
    assert cli.build_parser().parse_args(["login", "openrouter"]).func is cli.cmd_signin
    assert cli.build_parser().parse_args(["logout", "chatgpt"]).provider == "chatgpt"
