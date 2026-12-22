# QA harness

One command runs real-app tasks against the brain and the Windows client, records the screen and writes a report.

```bash
export CARGO_TARGET_DIR=C:/ft-qa
cargo build --manifest-path clients/Cargo.toml -p opendive-windows
.venv/Scripts/python.exe -m qa calculator          # or several names, or: all
.venv/Scripts/python.exe -m qa all --dry-run       # fake model and client, test picture, no focus
.venv/Scripts/python.exe -m pytest -p no:cacheprovider qa/tests
```

A real run records your whole desktop and lets the model act on your apps. Hold the screen, and close anything private first.

Each task gets `runs/qa/<stamp>-opendive/<task>/` with `result.json` (success, seconds, dollars, end-state check), `action-sheet.md`, `frames/`, `screen.mp4`, `telemetry/`, `brain.log` and `client.log`. `summary.md` lists the tasks. Then review with `reviewer-brief.md`.

- `success: null` means only the frame review can judge (Amazon, Gmail).
- `dollars: null` means a call had no known price, or the brain logged no usage.
- Test files go to a fresh temp folder. The Wikipedia task saves to Documents: it refuses to start if the file exists, and deletes only what the run made.
- Apps the agent opened stay open. The `clock` task's 10 minute timer is paused and then reset after its check (only that timer, and not if it was already running).
- The Gmail task needs `qa/local/accounts.json`: `{"gmail": "first address", "second": "second address"}` (`outlook` works for the second too). It is gitignored; the addresses are replaced in every text file of the report, but the video can show them.

## Safety

- The brain starts through `brain.py`: confirmations are forced on, anything that would replace a file asks, and the headless client declines at once, so no countdown is left waiting.
- The harness writes only to its report folder and a fresh temp folder, and reads Documents file dates to fail a run that changed one (`user_files_changed`).
- These rules cannot sandbox the agent: it acts on your real desktop. Watch the run, and press Esc twice to stop it.

The client runs in drive mode, so it moves your real mouse and types. It declines every confirmation.

## Voice speed

From session logs (`log_sessions = true`): `python -m qa voice [runs folder]` prints the median
from speech end to the first action.
