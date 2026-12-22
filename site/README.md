# OpenDive website

Static HTML and CSS, no build step. It is not published, and must not be until the owner approves it.

Preview from the repo root, then open http://127.0.0.1:8000/site/:

    python -m http.server --bind 127.0.0.1

To host it, put the contents of `site/` at the domain root and `design/` beside them at `/design/`. The page's `../design/` links work in both places. They would break on a sub-path such as `example.com/opendive/`.

## Before it goes live

- Fill every "Not measured" cell in the runs table from a recorded, measured run.
- `TODO(release)`: turn the disabled installer button into a link.
- Make the GitHub repo public, or the clone command and footer links fail.
- The page has one "still in progress" line under the hero. It names Voice, Background and Drive modes, the undo countdown and ChatGPT. Remove a name from that line only when its feature is proven on Windows (parity rows in brackets):
  - Voice (E1, E2): the app records the microphone.
  - Background mode (B13): recorded runs in real apps.
  - Drive mode (B14, G8): permission screen and takeover work. Also check the mouse question in the FAQ.
  - Undo countdown (C10, G3): the countdown works. Also check the Safety section, which describes it.
  - ChatGPT (D8): Codex sign-in works on Windows.
  When the line is empty, delete it.

