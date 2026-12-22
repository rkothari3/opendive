# OpenDive

Voice and text computer-use agent for Windows. Decisions: `docs/adr/`.

## Principle

Software is cheap, so taste is the moat. Polish (speed you can feel, a calm UI, clear words, sensible defaults) is part of correctness. Use the `impeccable` skill for UI and `humanizer` for user-facing copy.

## Agent skills

- Before publishing or fetching an issue or spec, read `docs/agents/issue-tracker.md` (local markdown under `.scratch/`).
- Before exploring code or naming a domain concept, read `docs/agents/domain.md` (`GLOSSARY.md`, `docs/adr/`).

## Build and test

- Before the first build in a worktree, set a short `CARGO_TARGET_DIR` unique to that worktree (for example `C:\ft`): long paths fail with LNK1104. Run the gate commands from `.github/workflows/ci.yml`.

## Testing rules

- E2e tests drive only the fixture apps this repo owns. The user's own apps are never driven or closed by a test.
- Tests that focus a window or send real input run only with `OPENDIVE_E2E_INPUT=1`, after checking that the foreground window belongs to the fixture's PID.
- Test runs never overwrite or delete a user file.
- Real-app QA runs only in a VM. The developer's own desktop is never a test target.
- API keys stay out of output and saved files.
- Before changing focus, overlay, hotkey or app-launch code, read `docs/agents/windows-gotchas.md`.
- Before changing a Brain rule, read `docs/agents/principles.md`, which lists each rule with its evidence.
