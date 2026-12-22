"""One credential at a time, in a clean environment (conftest clears it)."""

import pytest

from opendive import config, wincred
from opendive.cli import main
from opendive.config import PROFILES, load_config
from opendive.decide import get_decider

ENV = {
    "gemini": "GEMINI_API_KEY",
    "openai": "OPENAI_API_KEY",
    "anthropic": "ANTHROPIC_API_KEY",
    "openrouter": "OPENROUTER_API_KEY",
}


@pytest.fixture(autouse=True)
def clean(tmp_path, monkeypatch):
    import os

    for name in [n for n in os.environ if n.startswith("OPENDIVE_")]:
        monkeypatch.delenv(name)
    monkeypatch.setattr(config, "CONFIG_PATHS", [tmp_path / "none.toml"])


def specs(cfg):
    return cfg.provider, cfg.decider, cfg.stt, cfg.live_provider


@pytest.mark.parametrize("vendor", list(ENV))
def test_single_key(vendor, monkeypatch):
    monkeypatch.setenv(ENV[vendor], "test-key-value")
    cfg = load_config()
    want = PROFILES[vendor]
    live = want.get("live_provider", config.Config().live_provider)
    assert specs(cfg) == (want["provider"], want["decider"], want["stt"], live)
    assert get_decider(cfg.decider, cfg)
    assert ENV[vendor] in cfg.picked


def test_a_stored_key_counts(monkeypatch):
    monkeypatch.setattr(wincred, "read", lambda name: "stored-key" if name == "ANTHROPIC_API_KEY" else None)
    cfg = load_config()
    assert cfg.provider == PROFILES["anthropic"]["provider"]
    assert "Credential Manager" in cfg.picked


def test_chatgpt_sign_in(monkeypatch):
    monkeypatch.setattr(config, "_chatgpt_signed_in", lambda cfg: True)
    cfg = load_config()
    assert specs(cfg)[:3] == ("chatgpt:", "local", "whisper-local")


@pytest.mark.parametrize("vendor", ["ollama", "lmstudio"])
def test_local_server(vendor, monkeypatch):
    models = {vendor: ["llama3:8b", "qwen3-vl:8b"]}
    monkeypatch.setattr(config, "_local_models", lambda cfg, v: models.get(v, []))
    cfg = load_config()
    assert specs(cfg)[:3] == (f"{vendor}:qwen3-vl:8b", "local", "whisper-local")


def test_nothing_found_keeps_the_defaults():
    cfg = load_config()
    assert specs(cfg) == specs(config.Config())


def test_gemini_comes_first(monkeypatch):
    for name in ENV.values():
        monkeypatch.setenv(name, "test-key-value")
    assert load_config().provider == PROFILES["gemini"]["provider"]


def test_explicit_choices_win(monkeypatch, tmp_path):
    monkeypatch.setenv("GEMINI_API_KEY", "test-key-value")
    toml = tmp_path / "c.toml"
    toml.write_text('stt = "openai:whisper-1"\n')
    monkeypatch.setenv("OPENDIVE_DECIDER", "local")
    cfg = load_config(toml, {"provider": "openrouter:some/model"})
    assert specs(cfg)[:3] == ("openrouter:some/model", "local", "openai:whisper-1")


def test_an_explicit_local_planner_sends_nothing_out(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "test-key-value")
    cfg = load_config(overrides={"provider": "ollama:qwen3.5:9b"})
    assert (cfg.decider, cfg.stt) == ("local", "whisper-local")


def test_the_safety_checker_stays_with_the_planner(monkeypatch):
    monkeypatch.setenv("GEMINI_API_KEY", "test-key-value")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "test-key-value")
    cfg = load_config(overrides={"provider": "anthropic:claude-sonnet-5-5"})
    assert cfg.decider == PROFILES["anthropic"]["decider"]
    assert cfg.stt == PROFILES["gemini"]["stt"]


def test_key_env_is_seen_by_the_pick(monkeypatch):
    monkeypatch.setenv("MY_CLAUDE", "test-key-value")
    cfg = load_config(key_envs=[("anthropic", "MY_CLAUDE")])
    assert cfg.provider == PROFILES["anthropic"]["provider"]


def test_doctor_says_why(monkeypatch, capsys):
    monkeypatch.setenv("GEMINI_API_KEY", "test-key-value")
    assert main(["doctor"]) == 0
    out = capsys.readouterr().out
    assert "picked gemini:gemini-3.8-flash: found a key in GEMINI_API_KEY" in out
    assert "test-key-value" not in out
