"""`opendive bench live`: Live mode vs the planner loop on opendive-fixture (Windows).

Each run: a fresh opendive-fixture window (shown without focus), the Windows
client in background Private mode on that window, an in-process brain, and a
committed synthetic WAV sent through the same binary audio path a client mic
uses (no microphone, no speakers). The fixture prints `pressed name=...` when
its button is pressed, which verifies the run.

The client has no listen-only mode, so it is started with a `--text` that the
bench's brain drops; that keeps it connected while the audio drives the task.

`--fake-client` uses the client's fake backends instead: nothing on screen, so
it proves the model path only and counts the first command as the result.

The WAV was made with Windows' System.Speech (SetOutputToWaveFile, 24 kHz
16-bit mono) from: "Type Jev, J E V, in the Name field." <800 ms> "Then press
the Press me button."

Clocks (all on the brain's session clock):
  speech start / end   first and last voiced 20 ms frame of the WAV as sent
  first action         first acknowledged mutating command (click/type/press)
  verified             the fixture reported the button press with the name

Modes: live (voice into Live), planner (speech to text, then the planner),
typed (REQUEST_TEXT typed into a running Live session) and typed-planner (the
same text with Live off, so the planner runs). For typed modes speech start
and end are the moment the text is sent.

For the first action the run also keeps where its time went:
  frame                the frame it was planned on reached the brain (capture)
  decided              the brain had the command (model response)
  posted               the client posted the input (client clock, mapped)
  acked                the client's result reached the brain
"""

from __future__ import annotations

import array
import asyncio
import json
import math
import os
import shutil
import statistics
import struct
import subprocess
import tempfile
import time
import wave
from contextlib import AsyncExitStack, suppress
from dataclasses import asdict, dataclass, field
from pathlib import Path

from .audio.sources import resample
from .config import Config

REQUEST_TEXT = "Type Jev in the Name field. Then press the Press me button."
EXPECT = "pressed name=jev"
FIXTURE = "opendive-fixture"
KEEP_ALIVE = "bench: stay connected"
ROOT = Path(__file__).resolve().parents[2]
WAV = ROOT / "benchmarks" / "live" / "request.wav"
HEADER = struct.Struct(">BdI")
WIRE_RATE = 24_000
CHUNK_S = 0.04


@dataclass
class RunResult:
    mode: str
    run: int
    ok: bool = False
    speech_start: float | None = None
    speech_end: float | None = None
    first_action: float | None = None
    verified: float | None = None
    end_to_first_ms: float | None = None
    start_to_first_ms: float | None = None
    action_to_verified_ms: float | None = None
    end_to_verified_ms: float | None = None
    first_frame: float | None = None
    first_decided: float | None = None
    first_posted: float | None = None
    first_acked: float | None = None
    frame_to_decided_ms: float | None = None
    decided_to_posted_ms: float | None = None
    posted_to_acked_ms: float | None = None
    frames_to_model: int = 0
    active_s: float = 0.0
    frames_per_min: float = 0.0
    cost_usd: float = 0.0
    cost_per_min: float = 0.0
    model_calls: int = 0
    decisions: int = 0
    grounder_calls: int = 0
    actions: list[str] = field(default_factory=list)
    notes: list[str] = field(default_factory=list)


def read_wav(path: Path) -> tuple[bytes, int]:
    """Use the wire rate for both speech timing and playback."""
    with wave.open(str(path)) as w:
        if w.getsampwidth() != 2 or w.getnchannels() != 1:
            raise ValueError("need 16-bit mono WAV")
        return resample(w.readframes(w.getnframes()), w.getframerate(), WIRE_RATE), WIRE_RATE


def voiced_span(pcm: bytes, rate: int, threshold_db: float = -40.0) -> tuple[float, float]:
    """(first, last) voiced second, from 20 ms RMS frames."""
    a = array.array("h")
    a.frombytes(pcm)
    step = max(1, rate // 50)
    first, end = None, 0
    for i in range(0, len(a), step):
        seg = a[i : i + step]
        rms = math.sqrt(sum(x * x for x in seg) / len(seg)) / 32768
        if rms > 0 and 20 * math.log10(rms) > threshold_db:
            if first is None:
                first = i
            end = i + len(seg)
    if first is None:
        return 0.0, len(a) / rate
    return first / rate, end / rate


class CountingDecider:
    """Wraps a decider to count calls and images (for the cost estimate)."""

    def __init__(self, inner, counter: dict):
        self.inner = inner
        self.name = getattr(inner, "name", "decider")
        self.counter = counter

    async def decide(self, questions, **kw):
        self.counter["calls"] += 1
        self.counter["images"] += len(kw.get("images") or ())
        return await self.inner.decide(questions, **kw)


def decision_cost(counter: dict) -> float:
    return (counter["calls"] * 300 + counter["images"] * 1600) * 0.10 / 1e6


class Bench:
    def __init__(self, cfg: Config, *, opendive: Path, fixture: Path, out_dir: Path, fake_client=False, log=print):
        self.cfg = cfg
        self.opendive = opendive
        self.fixture = fixture
        self.out_dir = out_dir
        self.fake_client = fake_client
        self.log = log
        self.seconds = 60
        self.fixture_proc = None
        self.fixture_lines: list[str] = []
        self._fixture_reader = None
        self.hub = None
        self.port = 0
        self.server = None

    async def start_brain(self) -> None:
        from websockets.asyncio.server import serve

        from .server import Hub

        self.hub = Hub(self.cfg)
        self.server = await serve(self.hub.websocket, "127.0.0.1", 0, max_size=8 << 20, origins=[None])
        self.port = self.server.sockets[0].getsockname()[1]

    async def fixture_up(self) -> None:
        await self.fixture_down()
        self.fixture_lines = []
        self.fixture_proc = await asyncio.create_subprocess_exec(str(self.fixture), stdout=asyncio.subprocess.PIPE)
        ready = await asyncio.wait_for(self.fixture_proc.stdout.readline(), 10)
        if not ready.startswith(b"ready"):
            raise RuntimeError(f"{FIXTURE} did not come up")

        async def read(out):
            while line := await out.readline():
                self.fixture_lines.append(line.decode(errors="replace").strip())

        self._fixture_reader = asyncio.create_task(read(self.fixture_proc.stdout))

    async def fixture_down(self) -> None:
        """Ends only the fixture this bench started."""
        proc, self.fixture_proc = self.fixture_proc, None
        if proc is None:
            return
        with suppress(ProcessLookupError):
            proc.kill()
        await proc.wait()
        if self._fixture_reader:
            await self._fixture_reader

    def client_args(self) -> list[str]:
        where = ["--fake"] if self.fake_client else ["--private", FIXTURE]
        return [
            str(self.opendive),
            *where,
            "--brain",
            f"ws://127.0.0.1:{self.port}/v1/session",
            "--mode",
            "background",
            "--text",
            KEEP_ALIVE,
            "--seconds",
            str(self.seconds),
        ]

    async def client_up(self, log_path: Path):
        before = set(self.hub.sessions)
        async with AsyncExitStack() as startup:
            fh = startup.enter_context(log_path.open("w", encoding="utf-8"))
            proc = await asyncio.create_subprocess_exec(
                *self.client_args(),
                stdin=subprocess.DEVNULL,
                stdout=fh,
                stderr=subprocess.STDOUT,
            )

            async def reap():
                with suppress(ProcessLookupError):
                    proc.kill()
                await proc.wait()

            startup.push_async_callback(reap)
            for _ in range(100):
                await asyncio.sleep(0.1)
                new = set(self.hub.sessions) - before
                if new:
                    s = new.pop()
                    if await s.ring.wait_first(8):
                        startup.pop_all()
                        return proc, s, fh
                    break
        raise RuntimeError(f"the client did not connect or send frames (see {log_path})")

    async def stream_audio(self, s, pcm: bytes, rate: int, *, tail_s: float, stop: asyncio.Event) -> None:
        """Send the WAV in 40 ms chunks at real-time pace, then silence."""
        step = int(rate * CHUNK_S) * 2
        seq = 0
        t0 = time.monotonic()
        silence = b"\0" * step
        n_tail = int(tail_s / CHUNK_S)
        chunks = [pcm[i : i + step] for i in range(0, len(pcm), step)] + [silence] * n_tail
        for i, c in enumerate(chunks):
            if stop.is_set() and i * step >= len(pcm):
                return
            seq += 1
            s.media(HEADER.pack(2, s.clock.now(), seq) + c)
            delay = t0 + (i + 1) * CHUNK_S - time.monotonic()
            if delay > 0:
                await asyncio.sleep(delay)

    async def run_one(
        self,
        mode: str,
        i: int,
        pcm: bytes,
        rate: int,
        span: tuple[float, float],
        *,
        live_provider: str,
        planner: str,
        timeout_s: float,
    ) -> RunResult:
        import opendive.server.session as session_mod

        from .telemetry import Telemetry, read_run

        r = RunResult(mode, i)
        live = mode in ("live", "typed")
        typed = mode.startswith("typed")
        counter = {"calls": 0, "images": 0}
        orig = session_mod.get_decider
        session_mod.get_decider = lambda spec, cfg: CountingDecider(orig(spec, cfg), counter)
        receive = session_mod.Session.receive

        async def without_keep_alive(session, msg):
            if not (isinstance(msg, str) and KEEP_ALIVE in msg):
                await receive(session, msg)

        self.cfg.provider = planner
        self.seconds = int(timeout_s) + 30
        if not self.fake_client:
            await self.fixture_up()
        session_mod.Session.receive = without_keep_alive
        try:
            proc, s, fh = await self.client_up(self.out_dir / f"opendive-{mode}-{i}.log")
        except BaseException:
            session_mod.Session.receive, session_mod.get_decider = receive, orig
            await self.fixture_down()
            raise
        tele = None
        try:
            (self.out_dir / f"frame-{mode}-{i}.jpg").write_bytes(s.ring.newest().jpeg)
            if not live:
                tele = s.telemetry = Telemetry(self.out_dir / "runs", s.clock)
            else:
                await s.live_start(live_provider)
                agent = s.live
                await asyncio.sleep(1.5)
            stop = asyncio.Event()
            t0 = s.clock.now()
            audio = None
            if typed:
                r.speech_start = r.speech_end = t0
                await s.receive(json.dumps({"type": "input.text.append", "data": {"text": REQUEST_TEXT}}))
            else:
                r.speech_start, r.speech_end = t0 + span[0], t0 + span[1]
                tail = timeout_s if live else 0.0
                audio = asyncio.create_task(self.stream_audio(s, pcm, rate, tail_s=tail, stop=stop))
            if mode == "planner":
                await audio
                await s.receive(json.dumps({"type": "input.audio.end", "data": {}}))
            deadline = time.monotonic() + timeout_s
            while time.monotonic() < deadline:
                done = (
                    any(a[0] >= t0 for a in s.acted)
                    or (live and any(e.get("tool") == "act" for e in agent.trace))
                    if self.fake_client
                    else any(EXPECT in line.lower() for line in self.fixture_lines)
                )
                if done:
                    r.verified = s.clock.now()
                    r.ok = True
                    break
                await asyncio.sleep(0.05)
            stop.set()
            acted = [a for a in s.acted if a[0] >= t0]
            r.actions = [a[2] for a in acted]
            if acted:
                r.first_action = acted[0][0]
            first_marks(r, [a for a in s.action_times if a["acked_t"] >= t0])
            end = r.verified or s.clock.now()
            r.active_s = round(end - r.speech_start, 2)
            mins = max(r.active_s, 1e-3) / 60
            if live:
                summ = agent.summary()
                r.frames_to_model = agent.metrics.frames_sent
                r.model_calls = len(agent.metrics.tool_calls)
                g = agent.resolver.grounder
                r.grounder_calls = g.calls if g else 0
                r.cost_usd = summ["cost_usd"] or 0.0
                if g and g.calls:
                    from .live.base import PRICES

                    gm = PRICES.get(g.spec.split(":", 1)[-1], PRICES["gemini-3.5-flash-lite"])
                    r.cost_usd += (g.input_tokens * gm["in_image"] + g.output_tokens * gm["out_text"]) / 1e6
                r.notes += [f"usage {summ['usage']}", f"resolver {summ['resolver']}"] + [
                    f"error {e}" for e in summ["errors"]
                ]
                (self.out_dir / f"trace-{mode}-{i}.json").write_text(
                    json.dumps(agent.trace, indent=1, default=str), encoding="utf-8"
                )
                if audio:
                    audio.cancel()
                    await asyncio.gather(audio, return_exceptions=True)
            else:
                if s.job:
                    await asyncio.wait({s.job}, timeout=1)
                tele.close()
                from .live.base import PRICES, STT_PER_MIN

                pm = PRICES.get(planner.split(":", 1)[-1], PRICES["gemini-3.5-flash-lite"])
                ev = read_run(tele.path)
                turns = [e for e in ev if e["type"] == "turn_done"]
                tin = sum(e.get("input_tokens") or 0 for e in turns)
                tout = sum(e.get("output_tokens") or 0 for e in turns)
                r.model_calls = len(turns)
                r.frames_to_model = len(turns) * self.cfg.frames_per_turn
                stt_model = self.cfg.stt.split(":", 1)[-1]
                r.cost_usd = (tin * pm["in_image"] + tout * pm["out_text"]) / 1e6 + len(pcm) / 2 / rate / 60 * (
                    0.0 if typed or self.cfg.stt.startswith("fake") else STT_PER_MIN.get(stt_model, 0.003)
                )
                r.notes.append(f"planner tokens in={tin} out={tout} turns={len(turns)}")
                if s.last_error:
                    r.notes.append(f"error {s.last_error}")
            r.decisions = counter["calls"]
            paid_decider = self.cfg.decider.split(":", 1)[0] in {"openai", "openai-decisions", "decisions"}
            r.cost_usd = round(r.cost_usd + (decision_cost(counter) if paid_decider else 0.0), 5)
            r.frames_per_min = round(r.frames_to_model / mins, 1)
            r.cost_per_min = round(r.cost_usd / mins, 4)
            if r.first_action is not None:
                r.end_to_first_ms = round((r.first_action - r.speech_end) * 1000)
                r.start_to_first_ms = round((r.first_action - r.speech_start) * 1000)
                if r.verified is not None:
                    r.action_to_verified_ms = round((r.verified - r.first_action) * 1000)
            if r.verified is not None:
                r.end_to_verified_ms = round((r.verified - r.speech_end) * 1000)
        finally:
            session_mod.Session.receive, session_mod.get_decider = receive, orig
            if s.live is not None:
                await s.live_stop()
            await s.stop(False)
            if proc.returncode is not None:
                r.notes.append(f"opendive exited early with code {proc.returncode}")
            try:
                proc.terminate()
                await asyncio.wait_for(proc.wait(), 5)
            except ProcessLookupError:
                pass
            except TimeoutError:
                proc.kill()
            fh.close()
            await self.fixture_down()
        return r


def first_marks(r: RunResult, times: list[dict]) -> None:
    """Fill where the first action's time went from the session's marks."""
    if not times:
        return
    a = times[0]
    r.first_frame, r.first_decided, r.first_posted, r.first_acked = (
        a.get("frame_t"),
        a.get("decided_t"),
        a.get("posted_t"),
        a.get("acked_t"),
    )

    def gap(x, y):
        return round((y - x) * 1000) if x is not None and y is not None else None

    r.frame_to_decided_ms = gap(r.first_frame, r.first_decided)
    r.decided_to_posted_ms = gap(r.first_decided, r.first_posted)
    r.posted_to_acked_ms = gap(r.first_posted, r.first_acked)


def median(xs):
    xs = [x for x in xs if x is not None]
    return statistics.median(xs) if xs else None


def p95(xs):
    """Nearest-rank 95th percentile (with under 20 runs: the slowest)."""
    xs = sorted(x for x in xs if x is not None)
    return xs[max(0, math.ceil(0.95 * len(xs)) - 1)] if xs else None


def spread(values) -> str:
    """'median / p95 (n)' over the runs that have the value."""
    vs = [v for v in values if v is not None]
    return f"{_fmt(median(vs))} / {_fmt(p95(vs))} ({len(vs)})" if vs else "-"


def success_rate(rs) -> str:
    return f"{sum(r.ok for r in rs)}/{len(rs)} ({100 * sum(r.ok for r in rs) / len(rs):.0f}%)" if rs else "-"


def summary(results: list[RunResult]) -> list[dict]:
    """Per mode and client: runs, success rate, median and p95 of each latency."""
    out = []
    keys = (
        "end_to_first_ms",
        "start_to_first_ms",
        "action_to_verified_ms",
        "end_to_verified_ms",
        "frame_to_decided_ms",
        "decided_to_posted_ms",
        "posted_to_acked_ms",
    )
    for col in _columns(results):
        rs = [r for r in results if r.mode == col]
        row = {
            "mode": rs[0].mode,
            "runs": len(rs),
            "verified": sum(r.ok for r in rs),
            "success_rate": round(sum(r.ok for r in rs) / len(rs), 3),
            "failed_runs": [r.run for r in rs if not r.ok],
        }
        for k in keys:
            vs = [getattr(r, k) for r in rs if getattr(r, k) is not None]
            row[k] = {"n": len(vs), "median": median(vs), "p95": p95(vs)}
        out.append(row)
    return out


def _columns(results: list[RunResult]) -> list[str]:
    seen = list(dict.fromkeys(r.mode for r in results))
    return sorted(seen, key=lambda c: (c != "live", c))


def table(results: list[RunResult]) -> str:
    rows = [
        ("Runs verified (success rate)", success_rate),
        ("Speech end -> first action (ms), median / p95 (n)", lambda rs: spread(r.end_to_first_ms for r in rs)),
        ("Speech start -> first action (ms), median / p95 (n)", lambda rs: spread(r.start_to_first_ms for r in rs)),
        ("First action -> verified (ms), median / p95 (n)", lambda rs: spread(r.action_to_verified_ms for r in rs)),
        ("Speech end -> verified (ms), median / p95 (n)", lambda rs: spread(r.end_to_verified_ms for r in rs)),
        ("First action: capture -> model response (ms)", lambda rs: spread(r.frame_to_decided_ms for r in rs)),
        ("First action: model response -> input posted (ms)", lambda rs: spread(r.decided_to_posted_ms for r in rs)),
        ("First action: input posted -> result back (ms)", lambda rs: spread(r.posted_to_acked_ms for r in rs)),
        ("Frames to the model per minute", lambda rs: _fmt(median(r.frames_per_min for r in rs), 1)),
        ("Model calls (tool calls / planner turns)", lambda rs: _fmt(median(r.model_calls for r in rs), 1)),
        ("Decisions calls", lambda rs: _fmt(median(r.decisions for r in rs), 1)),
        ("Cost per run (USD, paid-tier prices)", lambda rs: _fmt(median(r.cost_usd for r in rs), 4)),
        ("Cost per active minute (USD)", lambda rs: _fmt(median(r.cost_per_min for r in rs), 4)),
    ]
    cols = _columns(results)
    head = "| Over runs (median unless stated) | " + " | ".join(cols) + " |"
    sep = "|---|" + "---:|" * len(cols)
    lines = [head, sep]
    for name, fn in rows:
        lines.append(f"| {name} | " + " | ".join(fn([r for r in results if r.mode == c]) for c in cols) + " |")
    failed = [f"{r.mode} run {r.run}: {'; '.join(r.notes)[:160] or 'not verified'}" for r in results if not r.ok]
    if failed:
        lines += ["", "Failed runs (all kept in results.json):"] + [f"  {f}" for f in failed]
    return "\n".join(lines)


def _fmt(v, nd=0):
    if v is None:
        return "-"
    return f"{v:.{nd}f}" if nd else f"{v:.0f}"


def client_binary(name: str) -> Path:
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "clients" / "target")
    return target / "debug" / f"{name}.exe"


async def bench_live(args, cfg: Config) -> int:
    opendive = Path(args.opendive or client_binary("opendive-windows"))
    fixture = Path(args.fixture or client_binary(FIXTURE))
    for p in (opendive,) if args.fake_client else (opendive, fixture):
        if not p.exists():
            print(f"missing {p}: cargo build --manifest-path clients/Cargo.toml -p opendive-windows")
            return 2
    out_dir = Path(args.out_dir or tempfile.mkdtemp(prefix="opendive-bench-"))
    out_dir.mkdir(parents=True, exist_ok=True)
    wav = Path(args.wav) if args.wav else WAV
    pcm, rate = read_wav(wav)
    span = voiced_span(pcm, rate)
    print(f"request: {wav} ({len(pcm) / 2 / rate:.2f} s, voiced {span[0]:.2f}-{span[1]:.2f} s)")
    if args.live_provider.startswith("fake"):
        cfg.grounder = ""
    if args.planner.startswith("fake"):
        cfg.stt = "fake:" + REQUEST_TEXT
    if args.live_provider.startswith("fake") and args.planner.startswith("fake") and not args.decider:
        cfg.decider = "local"
    bench = Bench(cfg, opendive=opendive, fixture=fixture, out_dir=out_dir, fake_client=args.fake_client)
    await bench.start_brain()
    results: list[RunResult] = []
    modes = [m.strip() for m in args.modes.split(",") if m.strip()]
    try:
        for i in range(1, args.runs + 1):
            for mode in modes:
                try:
                    r = await bench.run_one(
                        mode,
                        i,
                        pcm,
                        rate,
                        span,
                        live_provider=args.live_provider,
                        planner=args.planner,
                        timeout_s=args.timeout,
                    )
                except Exception as exc:
                    r = RunResult(mode, i, notes=[f"{type(exc).__name__}: {exc}"[:300]])
                results.append(r)
                print(
                    f"{r.mode:<8} run {i:>2}: {'OK ' if r.ok else 'FAIL'} end->act {_fmt(r.end_to_first_ms)} ms, "
                    f"act->verified {_fmt(r.action_to_verified_ms)} ms, end->verified {_fmt(r.end_to_verified_ms)} ms, "
                    f"frame->decided {_fmt(r.frame_to_decided_ms)} ms, "
                    f"decided->posted {_fmt(r.decided_to_posted_ms)} ms, "
                    f"frames/min {r.frames_per_min}, ${r.cost_usd:.4f} | {'; '.join(r.actions)[:120]}"
                )
                for n in r.notes:
                    if "error" in n.lower() or not r.ok:
                        print(f"           {n[:200]}")
                await asyncio.sleep(args.pause)
    finally:
        bench.server.close()
    print()
    print(table(results))
    out = out_dir / "results.json"
    out.write_text(
        json.dumps({"summary": summary(results), "runs": [asdict(r) for r in results]}, indent=1), encoding="utf-8"
    )
    print(f"\nraw results: {out}")
    if args.json:
        shutil.copy(out, args.json)
    return 0 if all(r.ok for r in results) else 1
