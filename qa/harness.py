"""Run one task against a brain and client, record it and write the report folder."""

from __future__ import annotations

import json
import os
import re
import shutil
import socket
import subprocess
import sys
import tempfile
import threading
import time
from contextlib import contextmanager
from dataclasses import dataclass
from pathlib import Path

from .sheet import FPS, write_sheet
from .tasks import Ctx, Precondition, Task, powershell

ROOT = Path(__file__).resolve().parents[1]
BRAIN = str(ROOT / "qa" / "brain.py")
LOCK = Path(tempfile.gettempdir()) / "opendive-qa-screen.lock"


class Busy(Exception):
    pass


@contextmanager
def screen_lock(path: Path = LOCK):
    """One run at a time owns the desktop. The OS drops the lock if the run dies."""
    import msvcrt

    with open(path, "a+b") as f:
        f.seek(0)
        try:
            msvcrt.locking(f.fileno(), msvcrt.LK_NBLCK, 1)
        except OSError as e:
            raise Busy("another QA run owns the screen") from e
        try:
            yield
        finally:
            f.seek(0)
            msvcrt.locking(f.fileno(), msvcrt.LK_UNLCK, 1)


@dataclass
class Stack:
    """Which OpenDive-shaped pair to drive."""

    name: str
    brain: list[str]
    client: Path
    cwd: Path
    env_prefix: str


def stack(client: str | None = None) -> Stack:
    target = Path(os.environ.get("CARGO_TARGET_DIR") or ROOT / "clients" / "target")
    exe = Path(client) if client else target / "debug" / "opendive-windows.exe"
    return Stack("opendive", [sys.executable, BRAIN, "opendive"], exe, ROOT, "OPENDIVE")


class Recorder:
    """ffmpeg at 5 fps. Takes no focus and sends no input. `source` replaces the desktop in dry runs."""

    DESKTOP = ["-framerate", str(FPS), "-f", "gdigrab", "-i", "desktop"]
    SYNTHETIC = ["-re", "-f", "lavfi", "-i", f"testsrc=size=640x360:rate={FPS}"]

    def __init__(self, path: Path, source: list[str]):
        self.path, self.source, self.p = path, source, None

    def start(self):
        ff = shutil.which("ffmpeg")
        if not ff:
            raise Precondition("ffmpeg is not on PATH (winget install --id Gyan.FFmpeg -e)")
        args = [ff, "-y", "-loglevel", "error", "-use_wallclock_as_timestamps", "1", *self.source, "-copyts",
                "-vf", "scale='min(1920,iw)':-2", "-c:v", "libx264", "-preset", "veryfast", "-crf", "32",
                "-pix_fmt", "yuv420p", str(self.path)]  # fmt: skip
        self.p = subprocess.Popen(args, stdin=subprocess.PIPE, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(1.5)

    def stop(self) -> Path | None:
        time.sleep(1.5)
        try:
            self.p.communicate(b"q", timeout=20)
        except subprocess.TimeoutExpired:
            self.p.kill()
            self.p.communicate()
        return self.path if self.path.is_file() and self.path.stat().st_size else None


def kill_tree(p: subprocess.Popen):
    """Only a PID this run started. /T because the venv's python.exe is a launcher with a child."""
    if p.poll() is None:
        subprocess.run(["taskkill", "/PID", str(p.pid), "/T", "/F"], capture_output=True)
        p.wait(10)


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def wait_listening(port: int, proc: subprocess.Popen, timeout: float = 30):
    end = time.time() + timeout
    while time.time() < end:
        if proc.poll() is not None:
            break
        try:
            socket.create_connection(("127.0.0.1", port), 0.5).close()
            return
        except OSError:
            time.sleep(0.1)
    raise RuntimeError("the brain did not start listening; see brain.log")


class Tail:
    """Reads the brain's telemetry while it is written and stamps each line's arrival time."""

    def __init__(self, folder: Path):
        self.folder, self.events, self.offsets = folder, [], {}
        self.done = threading.Event()
        self.thread = threading.Thread(target=self._run, daemon=True)
        self.thread.start()

    def _poll(self):
        for f in sorted(self.folder.glob("*.jsonl")):
            with f.open("rb") as fh:
                fh.seek(self.offsets.get(f, 0))
                for line in fh:
                    if not line.endswith(b"\n"):
                        break
                    self.offsets[f] = self.offsets.get(f, 0) + len(line)
                    self.events.append({**json.loads(line), "wall": time.time()})

    def _run(self):
        while not self.done.wait(0.05):
            self._poll()

    def close(self) -> list[dict]:
        self.done.set()
        self.thread.join(5)
        self._poll()
        return self.events


def drive(s: Stack, prompt: str, url: str, seconds: int, fake: bool, log) -> int:
    """Send one request and wait for the end. The one function to swap when the app drives instead of the CLI.

    OpenDive runs in drive mode: "yes" on stdin gives consent, then stdin closes, so every later
    question reads as no. A dry run asks for dry-run
    mode: the brain refuses a scripted `fake:` model in any other.
    """
    mode = "dry-run" if fake else "drive"
    args = [
        str(s.client),
        "--brain",
        url,
        "--text",
        prompt,
        "--mode",
        mode,
        "--seconds",
        str(seconds),
    ]
    p = subprocess.Popen(
        args + (["--fake"] if fake else []),
        stdin=subprocess.PIPE,
        stdout=log,
        stderr=subprocess.STDOUT,
    )
    try:
        try:
            if mode == "drive":
                p.stdin.write(b"yes\n")
            p.stdin.close()
        except OSError:
            pass
        return p.wait(seconds + 30)
    except subprocess.TimeoutExpired:
        return -1
    finally:
        if p.poll() is None:
            p.kill()
            p.wait(10)


def cost_usd(events: list[dict]) -> float | None:
    """Dollars from the `usage` events `opendive replay` adds up. None, never zero, when
    there are none or any call has no known price."""
    parts = [e.get("cost_usd") for e in events if e.get("type") == "usage"]
    return None if not parts or None in parts else round(sum(parts), 6)


def token_counts(events: list[dict]) -> dict[str, int | None]:
    """None when there are no calls or any call did not report that count."""
    calls = [e for e in events if e.get("type") == "usage"]
    out = {}
    for k in ("input_tokens", "output_tokens"):
        values = [e.get(k) for e in calls]
        out[k] = None if not values or None in values else sum(values)
    return out


def first_action_s(events: list[dict], t0: float) -> float | None:
    """Request sent to the first command that acts, from the brain's telemetry."""
    zero = min((e["wall"] - e["t"] for e in events if "t" in e), default=None)
    acted = [
        e["dispatched_t"]
        for e in events
        if e.get("type") == "timing"
        and e.get("dispatched_t") is not None
        and str(e.get("command")).split(" ")[0] not in {"say", "done", "ask", "wait", "inspect"}
    ]
    return round(zero + min(acted) - t0, 2) if acted and zero is not None else None


def model_of(log: Path) -> str | None:
    """What the brain said it listens with."""
    found = re.search(r"\(provider=(\S+) decider=([^\s)]+)", log.read_text(encoding="utf-8", errors="replace"))
    return f"{found[1]} + {found[2]}" if found else None


def redact(text: str, secrets: list[str]) -> str:
    for i, secret in enumerate(secrets, 1):
        text = re.sub(re.escape(secret), f"<account{i}>", text, flags=re.IGNORECASE)
    return text


def scrub(folder: Path, secrets: list[str]):
    """Account names never stay in a report's text files."""
    for f in folder.rglob("*"):
        if f.suffix in {".jsonl", ".log", ".md", ".json"}:
            text = f.read_text(encoding="utf-8", errors="replace")
            clean = redact(text, secrets)
            if clean != text:
                f.write_text(clean, encoding="utf-8")


def files_under(folder: Path) -> set[Path]:
    return {p for p in folder.rglob("*") if p.is_file() and not p.name.startswith("~$")}


def documents() -> Path:
    found = powershell("[Environment]::GetFolderPath('MyDocuments')")
    if not found:
        raise Precondition("could not locate the Documents folder")
    return Path(found)


def stamps(folder: Path, depth: int = 3) -> dict[Path, tuple[int, int]]:
    """(modified, size) of the user's files, to notice a run that changed one. Reads no contents."""
    found = {}
    for root, dirs, names in os.walk(folder):
        if len(Path(root).relative_to(folder).parts) >= depth - 1:
            dirs.clear()
        for n in names:
            if not n.startswith("~$"):
                try:
                    st = os.stat(os.path.join(root, n))
                except OSError:
                    continue
                found[Path(root, n)] = (st.st_mtime_ns, st.st_size)
    return found


def brain_env(prefix: str) -> dict[str, str]:
    """Environment wins over every config file, so a user's `confirmations = false` cannot
    let a risky step through: it asks, and the headless client declines at once."""
    return {
        **os.environ,
        f"{prefix}_CONFIRMATIONS": "true",
        f"{prefix}_TEST_RUN": "1",
        "PYTHONDONTWRITEBYTECODE": "1",
        "PYTHONUTF8": "1",
    }


def run_task(
    task: Task,
    s: Stack,
    out: Path,
    *,
    fake: bool,
    provider: str | None = None,
    decider: str | None = None,
    record: bool = True,
) -> dict:
    """The report folder `out` is new; scratch files go to their own fresh temp folder."""
    accounts: list[str] = []
    try:
        return _run(task, s, out, accounts, fake, provider, decider, record)
    except Exception as e:
        raise RuntimeError(redact(f"{type(e).__name__}: {e}", accounts)) from None
    finally:
        if out.is_dir():
            scrub(out, accounts)


def _run(
    task: Task,
    s: Stack,
    out: Path,
    accounts: list[str],
    fake: bool,
    provider: str | None,
    decider: str | None,
    record: bool,
) -> dict:
    if not s.client.is_file():
        raise Precondition(f"client not built: {s.client}")
    out.mkdir(parents=True)
    scratch = Path(tempfile.mkdtemp(prefix=f"opendive-qa-{task.name}-"))
    ctx = Ctx(scratch, documents(), fake=fake)
    ctx.before = task.setup(ctx)
    accounts += ctx.accounts
    had = {n for n in task.cleanup_documents if (ctx.documents / n).exists()}
    theirs = {} if fake else stamps(ctx.documents)
    started = time.time()
    initial = files_under(scratch)
    prompt, shown = ctx.fill(task.prompt), Ctx(scratch, ctx.documents).fill(task.prompt)
    env = brain_env(s.env_prefix)
    args = s.brain + ["serve", "--port", str(port := free_port()), "--runs-dir", str(out / "telemetry")]
    if fake:
        env[f"{s.env_prefix}_DATA_DIR"] = str(scratch.parent / (scratch.name + "-data"))
        args += ["--provider", "fake:demo", "--decider", "local"]
    else:
        args += ["--provider", provider] if provider else []
        args += ["--decider", decider] if decider else []
    recorder = Recorder(out / "screen.mp4", Recorder.SYNTHETIC if fake else Recorder.DESKTOP) if record else None
    mp4, brain, tail = None, None, None
    with open(out / "brain.log", "wb") as brain_log, open(out / "client.log", "wb") as client_log:
        try:
            brain = subprocess.Popen(args, cwd=s.cwd, env=env, stdout=brain_log, stderr=subprocess.STDOUT)
            wait_listening(port, brain)
            (out / "telemetry").mkdir(exist_ok=True)
            tail = Tail(out / "telemetry")
            if recorder:
                recorder.start()
            t0 = time.time()
            code = drive(s, prompt, f"ws://127.0.0.1:{port}/v1/session", task.seconds, fake, client_log)
            seconds = round(time.time() - t0, 2)
        finally:
            if recorder and recorder.p:
                mp4 = recorder.stop()
            events = tail.close() if tail else []
            if brain:
                kill_tree(brain)

    done = next((e for e in reversed(events) if e.get("type") == "run_done"), {})
    ctx.summary = done.get("summary") or ""
    try:
        ok, detail = task.check(ctx)
    finally:
        torn_down = "" if fake else task.teardown(ctx)
    allowed = {Path(ctx.fill(a)) for a in task.allowed}
    unexpected = sorted(str(p) for p in files_under(scratch) - initial - allowed)
    now = {} if fake else stamps(ctx.documents)
    touched = sorted(str(p) for p, was in theirs.items() if now.get(p) != was)
    if touched:
        ok, detail = False, f"files that were already in Documents changed or vanished; check them. {detail}"
    result = {
        "task": task.name,
        "stack": s.name,
        "fake": fake,
        "success": ok,
        "seconds": seconds,
        "dollars": cost_usd(events),
        "tokens": token_counts(events),
        "first_action_s": first_action_s(events, t0),
        "model": model_of(out / "brain.log"),
        "check": detail,
        "outcome": done.get("status"),
        "client_exit": code,
        "unexpected_files": unexpected,
        "user_files_changed": touched,
        "teardown": torn_down,
        "scratch": str(scratch),
        "request": shown,
        "cleaned": [] if fake else cleanup(task, ctx, had, started),
    }
    write_sheet(mp4, events, shown, out)
    brief = (Path(__file__).parent / "reviewer-brief.md").read_text(encoding="utf-8").split("\n---\n", 1)[1]
    prompt_file = brief.replace("{RUN_FOLDER}", str(out)).replace("{REQUEST}", shown)
    (out / "review-prompt.md").write_text(prompt_file.strip() + "\n", encoding="utf-8")
    (out / "result.json").write_text(json.dumps(result, indent=1), encoding="utf-8")
    return result


def cleanup(task: Task, ctx: Ctx, had: set[str], started: float) -> list[str]:
    """Deletes only the named Documents files that setup proved absent and that were created
    after the run started. Scratch stays as evidence; apps stay open."""
    removed = []
    for name in task.cleanup_documents:
        path = ctx.documents / name
        if name not in had and path.is_file() and created(path) >= started - 2:
            powershell(
                "Get-Process | Where-Object { $_.MainWindowTitle.Contains('"
                + path.stem.replace("'", "''")
                + "') } | ForEach-Object { [void]$_.CloseMainWindow() }"
            )
            for last in (False,) * 10 + (True,):
                try:
                    path.unlink()
                    removed.append(str(path))
                    break
                except OSError as e:
                    if last:
                        removed.append(f"NOT removed {path}: {e.strerror}")
                    else:
                        time.sleep(0.5)
    return removed


def created(path: Path) -> float:
    st = path.stat()
    return getattr(st, "st_birthtime", st.st_ctime)


def table(results: list[dict]) -> str:
    mark = {True: "yes", False: "no", None: "review"}
    lines = ["| task | stack | success | seconds | dollars |", "|---|---|---|---:|---:|"]
    for r in results:
        dollars = "-" if r.get("dollars") is None else f"{r['dollars']:.4f}"
        lines.append(
            f"| {r['task']} | {r['stack']} | {mark[r['success']] if 'error' not in r else 'error'} "
            f"| {r.get('seconds', '-')} | {dollars} |"
        )
    return "\n".join(lines)
