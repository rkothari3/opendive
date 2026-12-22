"""python -m qa calculator excel | all  [--dry-run]"""

from __future__ import annotations

import argparse
import json
import os
import sys
import time
from contextlib import nullcontext
from pathlib import Path
from statistics import median

from .harness import ROOT, Busy, run_task, screen_lock, stack, table
from .tasks import TASKS


def voice(args: list[str]) -> int:
    """Median speech end to first action, from the session logs (log_sessions = true)."""
    from opendive.config import load_config
    from opendive.telemetry import RunRecordError, iter_run

    runs = Path(args[0] if args else load_config().runs_dir)
    times: dict[str, list[int]] = {}
    for log in sorted(runs.glob("*.jsonl")):
        try:
            for r in iter_run(log):
                if r["type"] == "first_action":
                    times.setdefault(r["source"], []).append(r["ms"])
        except RunRecordError as e:
            print(f"{log.name}: {e}", file=sys.stderr)
    if not times:
        print(f"No voice requests with an action in {runs}. Set log_sessions = true, then talk to OpenDive.")
        return 1
    for source, ms in sorted(times.items()):
        n = f"{len(ms)} request{'s' if len(ms) > 1 else ''}"
        print(f"{source}: {n}, median {median(ms):.0f} ms, slowest {max(ms)} ms")
    return 0


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    if argv[:1] == ["voice"]:
        return voice(argv[1:])
    ap = argparse.ArgumentParser(prog="python -m qa")
    ap.add_argument("tasks", nargs="+", choices=[*TASKS, "all"])
    ap.add_argument("--dry-run", action="store_true", help="fake provider and client; a test picture, not the desktop")
    ap.add_argument("--provider", help="model (default: OpenDive's own config)")
    ap.add_argument("--decider", help="decider (default: OpenDive's own config)")
    ap.add_argument("--client", help="path to the Windows client exe")
    ap.add_argument("--no-record", action="store_true")
    ap.add_argument("--out", type=Path, default=ROOT / "runs" / "qa", help="report root (gitignored)")
    a = ap.parse_args(argv)
    if not a.dry_run:
        from opendive.config import load_config

        cfg = load_config()
        a.provider, a.decider = a.provider or cfg.provider, a.decider or cfg.decider
    names = list(TASKS) if "all" in a.tasks else a.tasks
    root = a.out / f"{time.strftime('%Y%m%d-%H%M%S')}-{os.getpid()}-opendive{'-dry' if a.dry_run else ''}"
    results = []
    try:
        with nullcontext() if a.dry_run else screen_lock():
            for name in names:
                try:
                    r = run_task(
                        TASKS[name], stack(a.client), root / name,
                        fake=a.dry_run, provider=a.provider, decider=a.decider, record=not a.no_record,
                    )  # fmt: skip
                except Exception as e:
                    r = {"task": name, "stack": "opendive", "success": False, "error": f"{type(e).__name__}: {e}"}
                    print(f"{name}: {r['error']}", file=sys.stderr)
                results.append(r)
    except Busy as e:
        print(e, file=sys.stderr)
        return 2
    root.mkdir(parents=True, exist_ok=True)
    (root / "summary.json").write_text(json.dumps(results, indent=1), encoding="utf-8")
    (root / "summary.md").write_text(table(results) + "\n", encoding="utf-8")
    print(table(results))
    print(f"report: {root}")
    if a.dry_run:
        return 1 if any("error" in r for r in results) else 0
    return 0 if all(r["success"] is not False for r in results) else 1


if __name__ == "__main__":
    sys.exit(main())
