# OpenDive for Windows

The Windows client: the shared Rust core (`../core`) plus real Windows
backends. One binary, `opendive-windows`, talks to the brain over the loopback
WebSocket.

```
opendive-windows [--brain ws://127.0.0.1:8765/v1/session] [--text "..."]
                 [--mode dry-run|background|guide] [--private APP] [--seconds N]
opendive-windows --fake ...      # fake backends, any OS: nothing captured or touched
```

Dry-run is the default. Full screen is the default capture scope; `--private
APP` (the executable name, e.g. `notepad`) binds the session to the topmost
running instance of that app (pid plus process creation time). The client
prints what it shares before the first frame, and Windows draws its yellow
capture border around it while the run lasts. Esc twice stops everything.

Command results and replies go to stdout. The exit status is 0 when the task
is done, when you stopped it with Esc twice, or when there was no `--text`
(a connection check); 1 when the brain stopped the task, `--seconds` ran out
first or the run failed (no brain, for one), with the reason on stderr; 2 for bad arguments, including a blank
`--text`.

If every build script fails on Windows with `LNK1104: cannot open file
...build_script_build-*.exe`, the checkout path is too long: files under
`clients\target` add about 130 characters, and the linker cannot open paths
over 260. Clone to a shorter path, or point Cargo at a short folder for the
session:

```powershell
$env:CARGO_TARGET_DIR = "C:\ft"
```

## What each part does

| Part | Windows API | Decisions (tested on any OS) |
|---|---|---|
| Process identity, window list | `OpenProcess` + `GetProcessTimes` (exited processes refused), `EnumWindows`, `IsWindowVisible`, `IsIconic`, `DWMWA_CLOAKED`, `DWMWA_EXTENDED_FRAME_BOUNDS` | `winlist.rs` |
| Capture, full screen | Windows.Graphics.Capture monitor item, D3D11 staging readback, WIC JPEG | `frame.rs` (crop, downscale to 1920 wide) |
| Capture, Private mode | one capture item per top-level window of the target, composited on black; no window or a failed window capture means no frame; `Frame.owner` is the target | `frame.rs` (composite), `winlist.rs` (paint order) |
| Accessibility | `IUIAutomation`, `ElementFromHandleBuildCache` on the target's windows, one cache request (control view, subtree) | `uia.rs` (`to_ax`, rect mapping, re-locating an element) |
| Secure fields | `IsPassword` cached; the value is never in the cache request and is read afterwards for plain fields only, never for a password field or under one; a password field is never acted on by element | `uia.rs` (`reads_value`, `plan_act`) |
| Act, background | `InvokePattern`, `TogglePattern`, `SelectionItemPattern`, `ExpandCollapsePattern`, `ValuePattern.SetValue`, `SetFocus`; raw lines as messages posted to the target's own windows (`WindowFromPoint` checked against the target; keys go to the target thread's focus window, or, when Windows reports none because the app is in the background, its caret window, active window, then topmost window). The pointer never moves. Shortcuts with modifiers need drive mode. | `uia.rs` (`plan_act`), `background.rs`, `winlist.rs` (`first_window`) |
| Act, drive | `SendInput`, every record tagged `EVENT_TAG` in `dwExtraInfo`; refused while the user holds left or right Shift, Ctrl, Alt or Win (keys the agent holds itself are left out); in Private mode every point and press must be on the target's window and keys go out only while it is in front; punctuation through `VkKeyScanExW` on the foreground layout | `keys.rs` (`drive`, `modifier_guard`, `require_on_target`) |
| Held keys and buttons | what the agent holds (`hold control`, `hold mouse`) is tracked and let go of on Esc twice, takeover, `release all`, a `SendInput` that Windows cuts short (including a character left half typed) and exit; `computer.input.nack` lists what was released | core `plan::Held`, `Input::release_all`; `keys.rs` |
| Esc twice, takeover | `WH_KEYBOARD_LL` and `WH_MOUSE_LL` on their own thread, never swallowing input; the session polls them between brain messages and before every command; if the hook loop fails (`GetMessageW` returns -1) the session stops as if Esc was pressed twice | `hooks.rs`, core `safety.rs`, `session.rs` (`poll_user`) |

Esc twice stops the session in every mode. Takeover (user input interrupting
the agent) applies while commands run or the agent holds a key or button,
and not in background or guide mode: the rest of the
batch never runs and held keys are let go.

Esc twice may not reach OpenDive while a window running as administrator
has focus: Windows does not pass input meant for an elevated window to a
non-elevated process's hooks. Click a normal window first, or close the
terminal running `opendive-windows`. The client says so before the first frame.

Drive mode needs your permission: the app asks once. The drive rules are tested
with fakes on any OS and on a real desktop by `tests/e2e_windows.rs` and
`tests/e2e_input.rs` (`OPENDIVE_E2E_INPUT=1`).

The session sends `platform: "windows"` in `session.create`, so the brain plans
ctrl shortcuts (`cmd` is the Windows key there), the safety gate confirms
Shift+Delete and checks other combos for risk, and typed text goes through
the Windows shell deny rules.

Coordinates: the client is per-monitor DPI aware (v2), so global points are
physical pixels and every display reports scale 1. Full-screen capture uses
the primary monitor (display 1). At startup, `--private APP` picks the monitor
showing the largest part of the app's topmost visible window. It stays on
that monitor for the session. If you move the app to another monitor, start
a new session there.

## Tests

```
cargo test --manifest-path clients/Cargo.toml -p opendive-windows
```

`tests/e2e_windows.rs` runs on a real Windows desktop only (set
`OPENDIVE_WINDOWS_E2E=1` to run it): it starts the brain
with a scripted fake model and the fixture app (`src/bin/fixture.rs`: a Name
field, a Password field holding a known secret, a button), binds to the
fixture in Private mode, types into the field and presses the button through
UI Automation, and checks that the fixture saw the press, the secret never
appeared in any tree, every read and frame was the fixture's, a full-screen
frame is a JPEG of the primary display, and the hooks turn the user's Esc
twice into a stop while ignoring the agent's own tagged Esc. The fixture shows
without taking the focus. The Esc and drive tests send real input, so they
also need `OPENDIVE_E2E_INPUT=1`, and they check before every send that the
fixture has the focus. `--skip full_screen` leaves out the one test that
captures the whole screen.

## Packaging

`packaging/build-installer.ps1` builds `packaging/out/OpenDive-<version>-x64-setup.exe`
(NSIS 3, pinned by URL and SHA-256; needs Rust):

```
powershell -ExecutionPolicy Bypass -File clients/windows/packaging/build-installer.ps1
```

It installs for the current user, without administrator rights, into
`%LOCALAPPDATA%\Programs\OpenDive`: the app, a standalone CPython in `brain\`
(pinned by SHA-256) with the brain and its `local-stt` extra, licence files in
`licences\`, and a Start menu entry. The app uses Microsoft's WebView2 runtime,
which Windows 11 includes. The `release` workflow builds the setup .exe for a `v*.*.*`
tag and attaches it to a draft release. Nothing publishes it.

**The setup .exe is not signed.** SmartScreen says "Windows protected your PC"; choose
**More info**, then **Run anyway**. Compare the file's SHA-256
(`Get-FileHash`) with the one the build printed.

**Uninstall** from Settings > Apps. It removes the program, its Start menu entry and its PATH entry, and keeps your data.
To remove that too:

1. Delete the folder `%USERPROFILE%\.opendive`.
2. Delete saved keys: in Credential Manager > Windows Credentials, remove the
   entries starting with `OpenDive/`. Before uninstalling you can also run
   `"%LOCALAPPDATA%\Programs\OpenDive\brain\python.exe" -m opendive key remove NAME`.
