# opendive-voice

Microphone, playback and Windows speech for the app. No audio is stored.

## Talking over the agent

`Mic::echo_mode()` says which of three modes is active. It can change while the
mic runs (another device, an effect switched off), so ask again when you draw.

| Mode | When | Talking over the agent |
| --- | --- | --- |
| `Cancelled` | Windows 11 reports its echo canceller on this mic, listening to the device we play on | works |
| `Gated` | it does not | does not work: the mic is silent while the agent speaks |
| `Open` | it does not, and the app called `set_headphones(true)` | works |

The app has to call `Player::clear()` when the user talks over the agent; an
open mic only lets the service hear them. Call `set_headphones` again after
restarting a lost `Mic`.

Windows 10 cannot report the effect, so it is always `Gated` or `Open`.

`Cancelled` is what Windows reports, not a measurement of how much echo is left.

## Check it by ear

1. Use speakers, not headphones, at a normal volume, and confirm the app shows `Cancelled`.
2. Start a voice chat and ask for a long answer; stay silent. It must finish without answering itself.
3. Ask again and say "stop" while it talks. It should stop within a second.
4. In the transcript, your turns must not contain the agent's words.
5. Note whether music or the agent's voice gets quieter while the mic is on.

## Tests

`cargo test -p opendive-voice`. `OPENDIVE_E2E_MIC=1` also opens the real mic and
speaker for a few seconds (silent, nothing stored); add `-- --nocapture` to see
this PC's mode.
