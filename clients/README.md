# Clients

The Rust side of OpenDive. The brain (Python, `src/opendive`) plans; this code captures the screen, reads accessibility and acts, over the protocol in `../protocol/`.

| Folder | What |
|---|---|
| `app` | The Windows app (Tauri): tray, command box, overlays, settings |
| `windows` | Windows backends, the headless client and the installer packaging |
| `core` | Session, safety and input logic, tested with fake backends |
| `protocol` | Wire types |
| `voice` | Microphone and speaker |
| `scripts` | Developer tools |

`opendive-windows probe` prints what the headless client can do on this PC: its capabilities, modes, displays, and whether screen capture and accessibility start. It reads only: no brain, no picture, no input.

`opendive-windows elements <app name>` (or `elements --pid <pid>`) prints the element list the client sees for one running app, one line per element: index, role, name, value, rect. Password fields show `[password]` and nothing else. It reads only: it never focuses a window, clicks, or types.

Build and test commands are in [CONTRIBUTING.md](../CONTRIBUTING.md).
