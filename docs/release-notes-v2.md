# OpenDive 2.0 release notes (draft, not released)

OpenDive 2.0 is a new start, rebuilt for Windows.

**New**

- A Windows app: tray, command box, hold to talk, on-screen companion and drawing, history and settings.
- Four modes: Dry run, Background, Drive and Guide. Drive is off until you allow it.
- Keys saved in Windows Credential Manager. `opendive key set|remove|list`.
- Sign in with OpenRouter: `opendive login openrouter`. ChatGPT sign-in is not available yet.
- The model is picked from what you have. A Gemini key alone is enough.
- Finds controls through Windows accessibility and reads back what it did.

**Known limits**

- Speed and success rate are measured on one laptop only; see [BENCHMARKS.md](../BENCHMARKS.md).
- The installer is not code-signed.
- In-app updates are built but off until a release is signed; see [updates.md](updates.md).
- Windows running as administrator are out of reach.
