# Contributing

## Setup

In PowerShell, on Windows:

```powershell
uv venv --python ">=3.11" .venv
uv pip install --python .venv\Scripts\python.exe -e ".[dev]"
.venv\Scripts\python.exe -m pytest -p no:cacheprovider
```

## Checks

CI runs on Windows. Run these before sending a change:

```powershell
uvx ruff check .
uvx ruff format --check .
$env:CARGO_TARGET_DIR = "C:\ft"    # short path, or the linker fails with LNK1104
cargo fmt --all --check --manifest-path clients\Cargo.toml
cargo clippy --workspace --all-targets --manifest-path clients\Cargo.toml -- -D warnings
cargo test --workspace --manifest-path clients\Cargo.toml
```

The Python brain is in `src/opendive`, the Rust app and Windows backends in `clients/`, the wire protocol in `protocol/` (change it first, then both sides).

## Rules

1. **Tests stay offline.** No network, no real input. Use `providers/fake.py`, `decide/fake.py`, `httpx.MockTransport` and synthetic frames. End-to-end tests drive only fixture apps in this repository.
2. **Dry run stays the default.** Anything that injects input goes through the safety gate and the kill switch.
3. **No vendor SDKs.** Provider adapters use httpx and follow `providers/base.py`.
4. **No telemetry.**
5. **Pin exact versions** of new dependencies and say why they are needed.
6. **No secrets** in code, tests, fixtures or history.
