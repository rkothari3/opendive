# Security

OpenDive can see your screen and, in Drive mode or with `--live`, use your mouse and keyboard. Treat it like any tool with those powers.

## Reporting a vulnerability

Please report privately to the maintainers, through a private security advisory on the repository once it is public. Do not open a public issue. We aim to reply within 7 days.

## What the project guarantees

- **Disclosure first.** The app says who your screen, voice and text go to, and sends nothing until you agree.
- **Stop.** Esc twice stops the run and releases held keys. In Drive mode, your mouse or keyboard input also stops it.
- **Confirmation.** Sending, deleting, paying, publishing and entering credentials ask first. The command line injects nothing unless you pass `--live` and confirm.
- **Passwords stay out.** Password field values are never read or sent.
- **No telemetry.**
- **Keys** are read from the environment or Windows Credential Manager. Config files only name the variable, logs record names, and provider errors are scrubbed.
- **Pinned dependencies.**

## What you should know

- Screenshots and app text go to the model provider you choose and to the safety checker. Use a local model if that is not acceptable.
- `runs\*.jsonl` holds prompts, typed text and model output. Keep it private.
- Programs running as you can read your saved keys, as they can any generic credential.
- On Windows, Esc may not reach OpenDive while an administrator window is in front.
