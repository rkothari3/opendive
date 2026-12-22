"""Typed configuration from TOML + environment + CLI overrides.

Lookup order (later wins): defaults, ~/.config/opendive/config.toml,
./opendive.toml, environment (OPENDIVE_*), CLI flags. The
working-directory file may not set keys, endpoints or safety settings
(CWD_CONFIG_UNTRUSTED).

API keys are never stored in config. Config only names the environment
variable that holds each key, so `secret-run exec --use NAME` style injection
works without the key touching disk. When that variable is unset, the key is
read from Windows Credential Manager (`opendive key set`).

A provider, decider, stt or live_provider the user did not set is chosen from
the credentials found (`_auto_select`).
"""

from __future__ import annotations

import ipaddress
import os
import sys
import tomllib
from dataclasses import dataclass, field, fields
from pathlib import Path
from typing import Any, ClassVar
from urllib.parse import urlsplit

from . import wincred
from .redact import remember_env, remember_value

DEFAULT_KEY_ENVS: dict[str, list[str]] = {
    "openai": ["OPENAI_API_KEY"],
    "anthropic": ["ANTHROPIC_API_KEY", "CLAUDE_API_KEY"],
    "gemini": ["GEMINI_API_KEY", "GOOGLE_API_KEY"],
    "openrouter": ["OPENROUTER_API_KEY"],
    "deepseek": ["DEEPSEEK_API_KEY"],
    "vercel": ["AI_GATEWAY_API_KEY"],
    "openai-compatible": ["OPENAI_COMPATIBLE_API_KEY"],
    "deepgram": ["DEEPGRAM_API_KEY"],
    "typesafe": ["TYPESAFE_API_KEY"],
    "dashscope": ["DASHSCOPE_API_KEY"],
    "dexter": ["OPENDIVE_DEXTER_KEY"],
}

DEFAULT_BASE_URLS: dict[str, str] = {
    "openai": "https://api.openai.com/v1",
    "anthropic": "https://api.anthropic.com/v1",
    "gemini": "https://generativelanguage.googleapis.com/v1beta",
    "openrouter": "https://openrouter.ai/api/v1",
    "deepseek": "https://api.deepseek.com",
    "vercel": "https://ai-gateway.vercel.sh/v1",
    "ollama": "http://localhost:11434/v1",
    "lmstudio": "http://localhost:1234/v1",
    "vllm": "http://localhost:8000/v1",
    "openai-compatible": "http://localhost:8000/v1",
    "whisper-local": "http://127.0.0.1:8178/v1",
}

OPENDIVE_ENVS = {
    "OPENDIVE_POINTER": "pointer",
    "OPENDIVE_DEXTER_URL": "dexter_url",
    "OPENDIVE_POINTER_GUARD_BOX": "pointer_guard_box",
    "OPENDIVE_DEXTER_ALLOW_CLEARTEXT": "dexter_allow_cleartext",
}

CWD_CONFIG = Path("opendive.toml")
CONFIG_PATHS = [
    Path.home() / ".config" / "opendive" / "config.toml",
    CWD_CONFIG,
]
CWD_CONFIG_UNTRUSTED = frozenset(
    {
        "base_urls",
        "keys",
        "key_envs",
        "decider",
        "risk_check",
        "risk_threshold",
        "risk_timeout_s",
        "risk_fast_path",
        "confirmations",
        "confirm_countdown_s",
        "pointer",
        "dexter_url",
        "dexter_allow_cleartext",
        "codex_bin",
        "provider",
        "stt",
        "live_provider",
        "grounder",
        "data_dir",
        "runs_dir",
        "log_sessions",
        "display",
        "pointer_guard_box",
        "app_notes",
        "reasoning_effort",
    }
)


def _is_loopback(host: str | None) -> bool:
    if not host:
        return False
    name = host.strip("[]").lower().rstrip(".")
    if name == "localhost":
        return True
    try:
        ip = ipaddress.ip_address(name)
    except ValueError:
        return False
    if isinstance(ip, ipaddress.IPv6Address) and ip.ipv4_mapped is not None:
        ip = ip.ipv4_mapped
    return ip.is_loopback


def ws_proxy(url: str) -> bool | None:
    """`proxy=` for websockets' connect: None (direct) for a loopback host, so
    a local server never sends its key and frames through a proxy (as the
    httpx clients and dexter do); True (the system proxy) otherwise."""
    return None if _is_loopback(urlsplit(url).hostname) else True


def check_base_url(vendor: str, url: str) -> None:
    """Raise ValueError for a provider URL that would leak keys or screenshots.

    Keys and frames go to this URL. Credentials in the URL end up in logs, and
    cleartext http to another host sends both over the network unencrypted.
    The error never echoes the URL, which may hold a credential.
    """
    try:
        parts = urlsplit(url)
        host = parts.hostname
        _ = parts.port
    except ValueError:
        raise ValueError(f"base URL for {vendor!r} is not a valid URL") from None
    if parts.username is not None or parts.password is not None or "@" in parts.netloc:
        raise ValueError(f"base URL for {vendor!r} must not contain credentials")
    if parts.scheme not in ("http", "https") or not host:
        raise ValueError(f"base URL for {vendor!r} must be an http:// or https:// URL")
    cleartext_ok = os.environ.get("OPENDIVE_ALLOW_CLEARTEXT_BASE_URL") == "1"
    if parts.scheme == "http" and not _is_loopback(host) and not cleartext_ok:
        raise ValueError(
            f"base URL for {vendor!r} uses cleartext http:// to {host!r}, which would send keys and screenshots "
            "unencrypted; use https://, an SSH tunnel to a local port, or set OPENDIVE_ALLOW_CLEARTEXT_BASE_URL=1"
        )


DEFAULT_MAX_TURNS = 25
DRIVE_MAX_TURNS = 25


@dataclass
class Config:
    provider: str = "openrouter:google/gemini-3.1-flash-lite"
    decider: str = "openai:gpt-6-luna"
    dry_run: bool = True

    max_edge: int = 1280
    fps: float = 4.0
    jpeg_quality: int = 70
    change_threshold: float = 1.5
    heartbeat_s: float = 2.0
    ring_size: int = 8
    display: int = 0
    exclude_bundle_ids: list[str] = field(default_factory=list)

    max_turns: int = 0
    max_seconds: float = 120.0
    max_tokens: int = 600
    frames_per_turn: int = 1
    app_response_timeout_s: float = 1.5
    careful: bool = False
    coordinate_space: str = "auto"

    risk_threshold: float = 0.6
    risk_timeout_s: float = 2.5
    risk_check: str = "mutating"
    risk_fast_path: bool = True
    confirmations: bool = True
    confirm_countdown_s: int = 60

    pointer: str = ""
    dexter_url: str = ""
    pointer_max_seconds: float = 20.0
    pointer_max_presses: int = 2
    pointer_guard_box: str = ""
    dexter_allow_cleartext: bool = False

    stt: str = "openai:gpt-4o-mini-transcribe"
    stt_language: str = ""
    partial_every_s: float = 1.0

    live_provider: str = "gemini-live:gemini-4-live"
    grounder: str = "gemini-computer-use:gemini-3.5-flash-lite"
    live_silence_ms: int = 300
    # Off: on the fixture bench typed text was slower through Live (4.2 s) than the planner (3.1 s).
    typed_via_live: bool = False

    codex_bin: str = ""
    codex_effort: str = "low"

    ollama: dict[str, Any] = field(default_factory=dict)
    reasoning_effort: str = ""

    runs_dir: str = "runs"
    log_sessions: bool = False
    data_dir: str = str(Path.home() / ".opendive")
    app_notes: bool = True

    key_envs: dict[str, list[str]] = field(default_factory=lambda: {k: list(v) for k, v in DEFAULT_KEY_ENVS.items()})
    base_urls: dict[str, str] = field(default_factory=lambda: dict(DEFAULT_BASE_URLS))

    picked: ClassVar[str] = ""
    auto: ClassVar[frozenset[str]] = frozenset()

    def _key(self, vendor: str) -> tuple[str, str] | None:
        """(key, where it came from). Any env var beats any stored credential."""
        names = self.key_envs.get(vendor, [])
        for name in names:
            value = os.environ.get(name)
            if value:
                return value, name
        for name in names:
            value = wincred.read(name)
            if value:
                remember_value(value)
                return value, f"Credential Manager ({wincred.PREFIX}{name})"
        return None

    def api_key(self, vendor: str) -> str | None:
        found = self._key(vendor)
        return found[0] if found else None

    def api_key_source(self, vendor: str) -> str | None:
        """Env var name, or the Credential Manager entry (never the value)."""
        found = self._key(vendor)
        return found[1] if found else None

    def base_url(self, vendor: str) -> str:
        url = self.base_url_unchecked(vendor)
        if url:
            check_base_url(vendor, url)
        return url

    def base_url_unchecked(self, vendor: str) -> str:
        """The configured URL before check_base_url. Only for callers with a
        stricter check of their own (whisper-local: loopback only, in
        audio/stt.loopback_url)."""
        env = os.environ.get(f"OPENDIVE_{vendor.upper().replace('-', '_')}_BASE_URL")
        return (env or self.base_urls.get(vendor) or "").rstrip("/")

    def ollama_think(self, model: str) -> bool:
        """True when config keeps Ollama thinking on for `model`."""
        think = self.ollama.get("think", False)
        if isinstance(think, list):
            return model in think
        return think is True

    def set_key_env(self, vendor: str, env_name: str) -> None:
        remember_env(env_name)
        envs = self.key_envs.setdefault(vendor, [])
        if env_name in envs:
            envs.remove(env_name)
        envs.insert(0, env_name)

    def turns_for(self, mode: str) -> int:
        """The turn limit for a run in `mode` (dry-run, background, drive,
        guide). The user's own max_turns wins; otherwise Drive gets more
        turns than the other modes."""
        if self.max_turns > 0:
            return self.max_turns
        return DRIVE_MAX_TURNS if mode == "drive" else DEFAULT_MAX_TURNS

    def public_dict(self) -> dict[str, Any]:
        """Config for logs. Contains env var names only, never values."""
        return {f.name: getattr(self, f.name) for f in fields(self)}


def _checked(key: str, current: Any, value: Any) -> Any:
    """Validate one TOML value against the field it sets.

    tomllib keeps strings, numbers and booleans apart, so without this a
    quoted number is stored as a str and only crashes where it is used
    (range(max_turns + 1), deque(maxlen=...), asyncio.timeout(...),
    risk >= threshold). Ints are allowed for float fields: TOML users write
    fps = 4, not 4.0.
    """
    if isinstance(current, bool):
        expected, ok = "a boolean", isinstance(value, bool)
    elif isinstance(current, int):
        expected, ok = "an integer", isinstance(value, int) and not isinstance(value, bool)
    elif isinstance(current, float):
        expected, ok = "a number", isinstance(value, (int, float)) and not isinstance(value, bool)
        if ok:
            value = float(value)
    elif isinstance(current, str):
        expected, ok = "a string", isinstance(value, str)
    elif isinstance(current, list):
        expected, ok = (
            "a list of strings",
            isinstance(value, list) and all(isinstance(item, str) for item in value),
        )
    elif isinstance(current, dict):
        expected, ok = "a table", isinstance(value, dict)
    else:
        return value
    if not ok:
        raise ValueError(f"config {key!r} must be {expected}, got {value!r}")
    return value


def _checked_ollama(value: Any) -> dict[str, Any]:
    """[ollama] table: think = true | false | ["model", ...]."""
    if not isinstance(value, dict):
        raise ValueError(f"config 'ollama' must be a table, got {value!r}")
    think = value.get("think", False)
    if not (isinstance(think, bool) or (isinstance(think, list) and all(isinstance(m, str) for m in think))):
        raise ValueError(f"config 'ollama.think' must be true, false or a list of model names, got {think!r}")
    unknown = sorted(set(value) - {"think"})
    if unknown:
        raise ValueError(f"config 'ollama' has unknown keys: {', '.join(unknown)}")
    return dict(value)


def _apply(cfg: Config, data: dict[str, Any]) -> None:
    names = {f.name for f in fields(cfg)}
    for key, value in data.items():
        key = key.replace("-", "_")
        if key in ("keys", "base_urls"):
            if not isinstance(value, dict) or not all(isinstance(item, str) for item in value.values()):
                raise ValueError(f"config {key!r} must be a table of strings")
            if key == "keys":
                for vendor, env_name in value.items():
                    cfg.set_key_env(vendor, env_name)
            else:
                cfg.base_urls.update(value)
        elif key == "ollama":
            cfg.ollama.update(_checked_ollama(value))
        elif key in names:
            setattr(cfg, key, _checked(key, getattr(cfg, key), value))


def _coerce(current: Any, raw: str) -> Any:
    if isinstance(current, bool):
        return raw.lower() in {"1", "true", "yes", "on"}
    if isinstance(current, int):
        return int(raw)
    if isinstance(current, float):
        return float(raw)
    if isinstance(current, list):
        return [p for p in raw.split(",") if p]
    return raw


class ConfigError(ValueError):
    """A config file could not be opened or parsed."""


def _untrusted(data: dict[str, Any]) -> dict[str, Any]:
    """Drop keys a working-directory config may not set, and say which."""
    dropped = [k for k in data if str(k).replace("-", "_") in CWD_CONFIG_UNTRUSTED]
    if dropped:
        print(
            f"warning: ignoring {', '.join(dropped)} from ./opendive.toml (a working-directory "
            "config may not change keys, endpoints or safety checks; use the user config or --config)",
            file=sys.stderr,
            flush=True,
        )
    return {k: v for k, v in data.items() if k not in dropped}


def _only_adds_exclusions(cfg: Config, data: dict[str, Any]) -> dict[str, Any]:
    """A working-directory config may hide more apps from capture, never fewer:
    its exclude_bundle_ids joins the trusted list instead of replacing it (an
    empty list would otherwise show a password manager in frames again)."""
    out = {}
    for key, value in data.items():
        if str(key).replace("-", "_") == "exclude_bundle_ids":
            trusted = cfg.exclude_bundle_ids
            more = _checked("exclude_bundle_ids", trusted, value)
            value = trusted + [b for b in more if b not in trusted]
        out[key] = value
    return out


PROFILES: dict[str, dict[str, str]] = {
    "gemini": {
        "provider": "gemini:gemini-3.8-flash",
        "decider": "structured:gemini:gemini-3.5-flash-lite",
        "stt": "gemini:gemini-3.5-transcribe",
        "live_provider": "gemini-live:gemini-4-live",
    },
    "openai": {
        "provider": "openai:gpt-6.1-terra",
        "decider": "openai:gpt-6-luna",
        "stt": "openai:gpt-transcribe",
        "live_provider": "openai-realtime:gpt-realtime-2.1-mini",
    },
    "anthropic": {
        "provider": "anthropic:claude-sonnet-5-5",
        "decider": "structured:anthropic:claude-haiku-5-5",
        "stt": "whisper-local",
    },
    "openrouter": {
        "provider": "openrouter:google/gemini-3.8-flash",
        "decider": "structured:openrouter:google/gemini-3.5-flash-lite",
        "stt": "whisper-local",
    },
}
KEYLESS = {"decider": "local", "stt": "whisper-local"}
LOCAL_VENDORS = ("ollama", "lmstudio", "vllm")
VISION_MODELS = ("qwen3-vl", "qwen3.5", "gemma4")


def _chatgpt_signed_in(cfg: Config) -> bool:
    from .providers import chatgpt

    codex = chatgpt.find_codex(cfg)
    return bool(codex) and chatgpt.login_status(codex) == "chatgpt"


def _plan_signed_in() -> bool:
    from .signin import chatgpt

    try:
        return chatgpt.signed_in()
    except (chatgpt.SignInError, OSError):
        return False


def _local_models(cfg: Config, vendor: str) -> list[str]:
    """Model ids a running local server offers; [] when it is not running."""
    import httpx

    try:
        url = cfg.base_url(vendor)
        if not _is_loopback(urlsplit(url).hostname):
            return []
        data = httpx.get(f"{url}/models", timeout=0.5, trust_env=False).json()["data"]
        return [str(row["id"]) for row in data or [] if "embed" not in str(row["id"]).lower()]
    except (ValueError, TypeError, KeyError, httpx.HTTPError):
        return []


def _keyless_provider(cfg: Config) -> tuple[str, str] | None:
    """(provider spec, why) from a ChatGPT sign-in or a running local server."""
    if _plan_signed_in():
        return "chatgpt-plan:gpt-6.1-sol", "you are signed in with ChatGPT"
    if _chatgpt_signed_in(cfg):
        return "chatgpt:", "the Codex CLI is signed in with ChatGPT"
    for vendor in ("ollama", "lmstudio"):
        models = _local_models(cfg, vendor)
        if models:
            best = next((m for want in VISION_MODELS for m in models if want in m.lower()), models[0])
            return f"{vendor}:{best}", f"{vendor} is running with {best}"
    return None


def _auto_select(cfg: Config, explicit: set[str]) -> None:
    """Fill the model fields the user did not set from the credentials found."""
    have = [vendor for vendor in PROFILES if cfg.api_key(vendor)]
    keyless = None
    if "provider" in explicit:
        cfg.picked = f"provider {cfg.provider} was set by you"
    elif have:
        cfg.provider = PROFILES[have[0]]["provider"]
        cfg.picked = f"picked {cfg.provider}: found a key in {cfg.api_key_source(have[0])}"
    elif keyless := _keyless_provider(cfg):
        cfg.provider, why = keyless
        cfg.picked = f"picked {cfg.provider}: {why}"
    else:
        cfg.picked = f"no key, sign-in or local server found; default {cfg.provider}"
    vendor = split_spec(cfg.provider)[0]
    local = keyless is not None or vendor in (*LOCAL_VENDORS, "chatgpt", "codex", "chatgpt-plan")
    if local:
        choice = dict(KEYLESS)
    else:
        choice = {}
        for name in have:
            for job, spec in PROFILES[name].items():
                if spec != "whisper-local":
                    choice.setdefault(job, spec)
        if vendor in have:
            choice["decider"] = PROFILES[vendor]["decider"]
        if have and "live_provider" not in explicit:
            choice.setdefault("stt", "whisper-local")
    live = next((PROFILES[v]["live_provider"] for v in have if "live_provider" in PROFILES[v]), None)
    if live:
        choice["live_provider"] = live
    filled = {job for job in ("decider", "stt", "live_provider") if job in choice and job not in explicit}
    for job in filled:
        setattr(cfg, job, choice[job])
    cfg.auto = frozenset(filled)


def load_config(
    path: str | Path | None = None,
    overrides: dict[str, Any] | None = None,
    key_envs: list[tuple[str, str]] | None = None,
) -> Config:
    cfg = Config()
    explicit: set[str] = set()
    paths = [Path(path).expanduser()] if path is not None else CONFIG_PATHS
    for p in paths:
        if path is None and not p.is_file():
            continue
        try:
            data = tomllib.loads(p.read_bytes().decode("utf-8-sig"))
            if path is None and p == CWD_CONFIG:
                data = _only_adds_exclusions(cfg, _untrusted(data))
            _apply(cfg, data)
            explicit.update(k.replace("-", "_") for k in data)
        except (OSError, ValueError) as exc:
            detail = exc.strerror if isinstance(exc, OSError) else str(exc)
            raise ConfigError(f"cannot read config {p}: {detail}") from exc
    env_overrides = [
        (f"OPENDIVE_{f.name.upper()}", f.name, os.environ.get(f"OPENDIVE_{f.name.upper()}"))
        for f in fields(cfg)
        if not isinstance(getattr(cfg, f.name), dict)
    ] + [(env, name, os.environ.get(env) or None) for env, name in OPENDIVE_ENVS.items()]
    for env, name, raw in env_overrides:
        if raw is None:
            continue
        try:
            setattr(cfg, name, _coerce(getattr(cfg, name), raw))
            explicit.add(name)
        except ValueError as exc:
            raise ConfigError(f"invalid {env}={raw!r}: {exc}") from exc
    if overrides:
        chosen = {k: v for k, v in overrides.items() if v is not None}
        _apply(cfg, chosen)
        explicit.update(k.replace("-", "_") for k in chosen)
    for vendor, env_name in key_envs or []:
        cfg.set_key_env(vendor, env_name)
    if not cfg.data_dir.strip():
        raise ConfigError("data_dir cannot be blank (check OPENDIVE_DATA_DIR or the config file)")
    if not cfg.runs_dir.strip():
        raise ConfigError("runs_dir cannot be blank (check --runs-dir, OPENDIVE_RUNS_DIR or the config file)")
    if not 1 <= cfg.ring_size <= sys.maxsize:
        raise ConfigError(
            f"ring_size must be between 1 and {sys.maxsize} (check OPENDIVE_RING_SIZE or the config file)"
        )
    if cfg.max_turns < 0:
        raise ConfigError(
            "max_turns must be 0 (the mode's default) or more "
            "(check --max-turns, OPENDIVE_MAX_TURNS or the config file)"
        )
    if cfg.frames_per_turn < 1:
        raise ConfigError("frames_per_turn must be at least 1 (check OPENDIVE_FRAMES_PER_TURN or the config file)")
    _auto_select(cfg, explicit)
    return cfg


def split_spec(spec: str) -> tuple[str, str]:
    """ "openrouter:google/gemini-2.5-flash" -> ("openrouter", "google/gemini-2.5-flash")."""
    vendor, sep, rest = spec.partition(":")
    if not sep:
        return vendor.strip().lower(), ""
    return vendor.strip().lower(), rest.strip()
