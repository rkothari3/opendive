# Windows gotchas

Each of these cost hours once. Read before changing focus, overlay, hotkey, or launch code.

## Focus

- **Foreground lock.** `SetForegroundWindow` is refused unless this process sent the last input. `opendive_windows::bring_to_front` first injects a zero-distance mouse move (`MOUSEEVENTF_MOVE` 0,0), then escalates with `AttachThreadInput`. Avoid the Alt-key trick: it opens menus in the target.
- **Window focus is not page focus.** A WebView2 window can be foreground while its page has no keyboard focus. After showing the bar, focus the page itself.
- **Loading webviews steal focus.** Any overlay webview that loads while the bar is open takes keyboard focus. Overlays are built once at startup and only hidden or shown between Sessions; keep it that way.
- **A plain `show()` activates.** Tauri's `focused(false)`/`focusable(false)` don't stop `show()` taking the foreground when Windows allows it (always on a CI runner; on a user's machine right after the hotkey). Show overlays inactive (`show_inactive` in `clients/app/src/sys.rs`).
- **A hidden window can still be the foreground.** Tauri focuses a new window even with `visible: false`, so at startup the hidden bar took the user's foreground. The bar is created with `focus: false`.
- **`is_focused()` is per-thread.** tao's `is_focused` reads `GetActiveWindow`, so it differs between machines and threads. Assert focus with the foreground window's PID instead.

## Tauri

- **Never create windows in the global-shortcut handler.** It runs on the main thread and window creation there freezes the app ("Not responding"). Do the work on another thread or ahead of time.

## Launching the app

- **Launch detached.** A `cmd &` child of a shell dies when the shell exits. Use a background task or a detached process.
- **Orphaned `msedgewebview2` processes** from a dead instance make the next launch fail with WebView2 `0x800700AA`. Kill them by the PIDs of the dead instance's process tree only.

- **Launch through ShellExecute, never a child process.** A child inherits our inheritable handles, so a caller reading our output waits until the launched app exits (the CLI hung). `launch` uses `ShellExecuteW`.
- **Windows Terminal hosts new consoles**, ignoring `-WindowStyle Hidden`, so launching `powershell` opens a terminal window the Session can mistake for the app. Tests launch fixtures with `conhost.exe --headless powershell ...`.

## Input and takeover

- **Background first.** Hands never take the foreground on their own: Actions that need it (typing, key presses, Focus, Select and Scroll on WinForms, controls without patterns) fail with a needs-foreground error unless the target is already in front. The Session narrates, calls `allow_foreground(true)` and retries once. Tests that must focus call `allow_foreground` around the `focus` Action.
- **Drag is synthetic mouse input** (press, ten small moves, release; sliders track the moves, not just the end) and needs the foreground like typing. Fixture controls near the bottom of the form sat where clicks did not land, so keep clickable fixture controls in the upper half.
- **Injected input is invisible to Takeover by design** (`LLMHF_INJECTED`/`LLKHF_INJECTED` are filtered), so Esc-twice and mouse-move Takeover can only be tested by a human.
- **The WinForms fixture is slow to snapshot cold** (160–185 ms vs ~100 ms warm), and its state JSON may start with a UTF-8 BOM.

## Real apps (Office, Chromium, Electron)

- **A pattern call that returns Ok proves nothing.** Excel cells, Outlook's WebView2 Subject and Word's ribbon all accepted `SetValue`/`Toggle` and did nothing. Hands read the value or toggle state back; if it did not stick they type it in (grid cells: select, type, Enter, never Ctrl+A, which selects every cell) and fail with a reason when nothing works. Read-only fields fail at once.
- **Never send keys blind.** Before any synthetic key, the target (or a window of its process) must be the foreground window, and for an element target the keyboard must really be on it. Otherwise text lands in whatever had focus (A5's text piled into A1).
- **Chromium roots read as not enabled** and the tree is sparse until a UIA client has been connected for a moment. The Snapshot never marks a window root disabled, and re-reads once after 300 ms when a `Chrome_WidgetWin*` window comes back tiny.
- **VS Code (Electron) editor text is not exposed** unless the app runs in screen reader mode (`editor.accessibilitySupport: "on"`, or Alt+F1 / Shift+Alt+F1 in the editor). Without it the Monaco editor shows as an empty, unnamed region; nothing built for it. A future one-liner: launch with `--force-renderer-accessibility`.
- A click posted to a background window can still bring it forward when the app that got the last real input has exited: Windows' foreground protection follows that app. Input tests click their front window first, as a person would.
- `EnumWindows` leaves out shell panels (Quick Settings, notifications). Read the foreground window as well, or their controls look empty.
