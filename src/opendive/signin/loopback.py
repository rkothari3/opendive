"""OAuth with PKCE: a one-shot callback listener on 127.0.0.1."""

from __future__ import annotations

import base64
import hashlib
import hmac
import secrets
import time
from http.server import BaseHTTPRequestHandler, HTTPServer
from urllib.parse import parse_qs, urlsplit

TIMEOUT = 300.0
_PAGE = b"<!doctype html><meta charset=utf-8><title>OpenDive</title><p>Done. Close this tab and go back to OpenDive."


class SignInError(Exception):
    """Words safe to show: never a code, verifier or token."""


def pkce() -> tuple[str, str]:
    """(verifier, S256 challenge)."""
    verifier = secrets.token_urlsafe(48)
    digest = hashlib.sha256(verifier.encode("ascii")).digest()
    return verifier, base64.urlsafe_b64encode(digest).rstrip(b"=").decode("ascii")


class Listener:
    """Takes one callback that carries our `state`, then nothing else. Use as a
    context manager: the port is closed however the sign-in ends."""

    def __init__(self, path: str):
        self.path, self.state = path, secrets.token_urlsafe(32)
        self.answer: dict[str, str] | None = None
        owner = self

        class Handler(BaseHTTPRequestHandler):
            timeout = 5

            def do_GET(self):
                url = urlsplit(self.path)
                query = {k: v[0] for k, v in parse_qs(url.query).items()}
                ok = (
                    owner.answer is None
                    and url.path == owner.path
                    and hmac.compare_digest(query.get("state", "").encode(), owner.state.encode())
                )
                self.send_response(200 if ok else 400)
                self.send_header("Content-Type", "text/html; charset=utf-8")
                self.send_header("Cache-Control", "no-store")
                self.end_headers()
                if ok:
                    owner.answer = query
                    self.wfile.write(_PAGE)

            def log_message(self, *args):
                pass

        class Server(HTTPServer):
            allow_reuse_address = False

            def handle_error(self, request, client_address):
                pass

        self._server = Server(("127.0.0.1", 0), Handler)
        self.port = self._server.server_address[1]

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self._server.server_close()

    def wait(self, timeout: float | None = None) -> dict[str, str]:
        deadline = time.monotonic() + (TIMEOUT if timeout is None else timeout)
        while self.answer is None:
            left = deadline - time.monotonic()
            if left <= 0:
                raise SignInError("Sign-in timed out. Nothing was saved.")
            self._server.timeout = min(left, 0.5)
            self._server.handle_request()
        return self.answer
