"""Offline regressions for the Windows live benchmark (no capture, window or input)."""

import asyncio
from pathlib import Path

import pytest

from opendive import bench_live
from opendive.audio.sources import write_wav
from opendive.config import Config


@pytest.mark.parametrize("source_rate", [16_000, 24_000, 44_100, 48_000])
def test_read_wav_preserves_speech_timing_at_wire_rate(tmp_path, source_rate):
    path = tmp_path / "request.wav"
    half_second = source_rate // 2
    source = b"\x00\x00" * half_second + b"\x00\x10" * half_second
    write_wav(path, source, source_rate)

    pcm, rate = bench_live.read_wav(path)
    assert rate == 24_000
    assert len(pcm) == 24_000 * 2
    assert any(pcm[len(pcm) // 2 :])
    assert bench_live.voiced_span(pcm, rate) == pytest.approx((0.5, 1.0))
    if source_rate == 24_000:
        assert pcm == source


@pytest.mark.parametrize("override", [False, True])
def test_bench_picks_the_built_windows_client_or_override(monkeypatch, tmp_path, override):
    from opendive.cli import build_parser

    monkeypatch.setenv("CARGO_TARGET_DIR", str(tmp_path))
    built = tmp_path / "debug"
    built.mkdir()
    expected = tmp_path / "chosen.exe" if override else built / "opendive-windows.exe"
    for p in (expected, built / "opendive-fixture.exe"):
        p.touch()
    argv = ["bench", "live", "--out-dir", str(tmp_path)]
    if override:
        argv.extend(["--opendive", str(expected)])
    args = build_parser().parse_args(argv)

    class Selected(Exception):
        pass

    def bench(_cfg, *, opendive: Path, fixture, out_dir, fake_client):
        assert opendive == expected and fixture == built / "opendive-fixture.exe" and not fake_client
        raise Selected

    monkeypatch.setattr(bench_live, "Bench", bench)
    with pytest.raises(Selected):
        asyncio.run(bench_live.bench_live(args, Config()))


def make_bench(tmp_path):
    return bench_live.Bench(Config(), opendive=tmp_path / "opendive", fixture=tmp_path / "fixture", out_dir=tmp_path)


def test_client_only_ever_sees_the_fixture_unless_it_is_fake(tmp_path):
    bench = make_bench(tmp_path)
    args = bench.client_args()
    assert args[1:3] == ["--private", "opendive-fixture"]
    bench.fake_client = True
    assert bench.client_args()[1] == "--fake"
    assert bench_live.KEEP_ALIVE in bench.client_args()


def run(mode="planner", i=1, ok=True, **ms):
    r = bench_live.RunResult(mode, i, ok=ok)
    for k, v in ms.items():
        setattr(r, k, v)
    return r


def test_p95_is_nearest_rank_and_skips_missing_values():
    assert bench_live.p95([]) is None
    assert bench_live.p95([None, 7]) == 7
    assert bench_live.p95(range(1, 21)) == 19
    assert bench_live.p95(range(1, 11)) == 10
    assert bench_live.spread([-120, 300, None, 80]) == "80 / 300 (3)"


def test_first_action_marks_split_where_the_time_went():
    r = run()
    bench_live.first_marks(
        r,
        [
            dict(line="click 1 2", frame_t=10.0, decided_t=11.25, posted_t=11.3, acked_t=11.32),
            dict(line="press enter", frame_t=12.0, decided_t=13.0, posted_t=13.1, acked_t=13.2),
        ],
    )
    assert (r.first_frame, r.first_decided, r.first_posted, r.first_acked) == (10.0, 11.25, 11.3, 11.32)
    assert (r.frame_to_decided_ms, r.decided_to_posted_ms, r.posted_to_acked_ms) == (1250, 50, 20)
    r = run()
    bench_live.first_marks(r, [dict(line="click 1 2", frame_t=10.0, decided_t=11.0, posted_t=None, acked_t=11.5)])
    assert r.frame_to_decided_ms == 1000 and r.decided_to_posted_ms is None and r.posted_to_acked_ms is None


def test_summary_and_table_report_runs_success_rate_median_p95_and_failures():
    results = [
        run(i=1, end_to_first_ms=-200, end_to_verified_ms=4000, decided_to_posted_ms=40),
        run(i=2, end_to_first_ms=300, end_to_verified_ms=5000, decided_to_posted_ms=60),
        run(i=3, ok=False, end_to_first_ms=900),
        run(mode="live", i=1, end_to_first_ms=500, decided_to_posted_ms=650),
    ]
    results[2].notes.append("TimeoutError: no result")
    rows = {row["mode"]: row for row in bench_live.summary(results)}
    head = rows["planner"]
    assert head["runs"] == 3 and head["verified"] == 2 and head["success_rate"] == 0.667
    assert head["failed_runs"] == [3]
    assert head["end_to_first_ms"] == {"n": 3, "median": 300, "p95": 900}
    assert head["decided_to_posted_ms"] == {"n": 2, "median": 50.0, "p95": 60}
    assert rows["live"]["decided_to_posted_ms"]["median"] == 650

    text = bench_live.table(results)
    assert "| live | planner |" in text
    assert "| Runs verified (success rate) | 1/1 (100%) | 2/3 (67%) |" in text
    assert "| Speech end -> first action (ms), median / p95 (n) | 500 / 500 (1) | 300 / 900 (3) |" in text
    assert "model response -> input posted" in text
    assert "planner run 3: TimeoutError: no result" in text


def test_bench_runs_each_mode_and_writes_the_summary(monkeypatch, tmp_path):
    import json

    from opendive.cli import build_parser

    seen = []

    class FakeBench(bench_live.Bench):
        async def start_brain(self):
            self.server = type("S", (), {"close": lambda self: None})()

        async def run_one(self, mode, i, *_a, **_k):
            seen.append((mode, i))
            return run(mode, i, ok=mode == "planner", end_to_first_ms=100 * i)

    monkeypatch.setattr(bench_live, "Bench", FakeBench)
    argv = ["bench", "live", "--fake-client", "--opendive", __file__, "--out-dir", str(tmp_path)]
    argv += ["--runs", "2", "--modes", "planner,live", "--planner", "fake:other", "--pause", "0"]
    args = build_parser().parse_args(argv)
    assert asyncio.run(bench_live.bench_live(args, Config())) == 1
    assert seen == [("planner", 1), ("live", 1), ("planner", 2), ("live", 2)]
    data = json.loads((tmp_path / "results.json").read_text())
    assert [(row["mode"], row["runs"], row["verified"]) for row in data["summary"]] == [
        ("live", 2, 0),
        ("planner", 2, 2),
    ]
