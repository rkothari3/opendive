"""Action Sheet: telemetry plus the recording, as Markdown a reviewer can read."""

from __future__ import annotations

import json
import math
import shutil
import subprocess
from pathlib import Path

FPS = 5


def build_sheet(events: list[dict], video_start: float, length_s: float) -> dict:
    """Pure. Events carry `wall` (Unix s); `timing` events also carry the session-clock `dispatched_t`."""
    zero = min((e["wall"] - e["t"] for e in events if "t" in e), default=video_start)

    def off(t):
        return zero + t - video_start

    done = next((e for e in reversed(events) if e.get("type") == "run_done"), None)
    acts = sorted(
        (e for e in events if e.get("type") == "timing" and e.get("command")),
        key=lambda e: (e.get("turn", 0), e.get("index", 0)),
    )
    starts = [off(a.get("dispatched_t") or a.get("line_done_t") or a.get("t", 0)) for a in acts]
    end = off(done["t"]) if done else length_s

    def clamp(x):
        return round(math.floor(max(0, min(x, length_s - 1 / FPS)) * FPS + 1e-6) / FPS, 3)

    def label(t):
        if done and t >= end:
            return "after the outcome"
        n = sum(s <= t for s in starts)
        return f"Action {n}: {acts[n - 1]['command']}" if n else "before first action"

    rows = []
    for i, (a, start) in enumerate(zip(acts, starts)):
        nxt = starts[i + 1] if i + 1 < len(acts) else end
        rows.append(
            {
                "n": i + 1,
                "command": a["command"],
                "duration": round(nxt - start, 3),
                "before": clamp(start - 0.1),
                "after": clamp(nxt - 0.1),
            }
        )
    film = [(t, label(t)) for t in range(math.ceil(length_s))]
    return {"outcome": done, "rows": rows, "filmstrip": film}


def render_md(sheet: dict, request: str, folder: str | None) -> str:
    """`folder` holds the frames; None means nothing was recorded."""
    md = [f"# Action Sheet\n\n## Request\n\n{request}\n"]
    if folder:
        md.append("## Filmstrip\n")
        md += [f"**{t}s** {label}\n\n![]({folder}/film_{t + 1:03d}.png)\n" for t, label in sheet["filmstrip"]]
    md.append("## Actions\n")
    for r in sheet["rows"]:
        md.append(f"### Action {r['n']}: `{r['command']}`\n\n- duration: {r['duration']}s\n")
        if folder:
            md.append(f"before: ![]({folder}/a{r['n']}_before.png)\n\nafter: ![]({folder}/a{r['n']}_after.png)\n")
    out = sheet["outcome"] or {}
    md.append(f"## Outcome: {out.get('status', 'none')}\n\n{out.get('summary', '')}\n")
    if folder:
        md.append(f"![]({folder}/end.png)\n")
    return "\n".join(md)


def probe(mp4: Path) -> tuple[float, float]:
    """The first frame's wall time (ffmpeg stamped frames with it) and the length."""
    p = subprocess.run(
        ["ffprobe", "-v", "error", "-show_entries", "format=start_time,duration", "-of", "json", str(mp4)],
        capture_output=True, text=True, check=True,
    )  # fmt: skip
    f = json.loads(p.stdout)["format"]
    return float(f["start_time"]), float(f["duration"])


def write_sheet(mp4: Path | None, events: list[dict], request: str, run_dir: Path) -> None:
    if not mp4:
        (run_dir / "action-sheet.md").write_text(render_md(build_sheet(events, 0, 0), request, None), encoding="utf-8")
        return
    start, length = probe(mp4)
    sheet = build_sheet(events, start, length)
    folder = run_dir / "frames"
    folder.mkdir()
    ff = [shutil.which("ffmpeg"), "-y", "-loglevel", "error"]
    subprocess.run(ff + ["-i", str(mp4), "-vf", "fps=1,scale=960:-2", str(folder / "film_%03d.png")], check=True)
    shots = [(f"a{r['n']}_{k}", r[k]) for r in sheet["rows"] for k in ("before", "after")]
    for name, at in shots + [("end", max(0, length - 1 / FPS))]:
        subprocess.run(ff + ["-ss", str(at), "-i", str(mp4), "-frames:v", "1", str(folder / f"{name}.png")], check=True)
    (run_dir / "action-sheet.md").write_text(render_md(sheet, request, folder.name), encoding="utf-8")
