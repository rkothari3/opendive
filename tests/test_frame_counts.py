"""Bad frame counts should stop before capture or a planner turn."""

import sys
from unittest.mock import AsyncMock

import pytest

from opendive import cli
from opendive.config import load_config


@pytest.mark.parametrize(
    "name, value",
    [
        ("ring_size", -1),
        ("ring_size", 0),
        ("ring_size", sys.maxsize + 1),
        ("frames_per_turn", -1),
        ("frames_per_turn", 0),
    ],
)
@pytest.mark.parametrize("source", ["toml", "environment"])
def test_invalid_count_stops_before_run(tmp_path, monkeypatch, capsys, name, value, source):
    config = tmp_path / "config.toml"
    env = f"OPENDIVE_{name.upper()}"
    monkeypatch.delenv(env, raising=False)
    if source == "toml":
        config.write_text(f"{name} = {value}\n", encoding="utf-8")
    else:
        config.write_text("", encoding="utf-8")
        monkeypatch.setenv(env, str(value))
    run = AsyncMock(return_value=0)
    monkeypatch.setattr(cli, "_run_async", run)

    assert cli.main(["run", "--config", str(config), "--text", "test", "--dry-run"]) == 2
    assert name in capsys.readouterr().err
    run.assert_not_called()


def test_positive_counts_can_override_lower_priority_values(tmp_path, monkeypatch):
    config = tmp_path / "config.toml"
    config.write_text("ring_size = 0\n", encoding="utf-8")
    monkeypatch.setenv("OPENDIVE_RING_SIZE", "1")
    monkeypatch.setenv("OPENDIVE_FRAMES_PER_TURN", "0")

    cfg = load_config(config, {"frames_per_turn": 2})
    assert (cfg.ring_size, cfg.frames_per_turn) == (1, 2)
