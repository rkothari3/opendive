# OpenDive design

One system for the Windows app and the website. Values live in [`design/tokens.css`](design/tokens.css); this file says how to use them. If the two disagree, the token file wins.

## Idea: hands off the computer

You ask, you let go, and the work gets done while you watch or walk away. Every picture shows one of those moments. People are relaxed and their hands are free. One yellow cursor does the work, and it is always OpenDive.

The website runs through one day: sunrise at the top, full day in the middle, evening for the dark part. The dark theme is the same place before dawn, drawn again, not inverted.

Use `design/fonts.css`, then `design/tokens.css`. Light and dark follow the system through `light-dark()`. To force a dark block inside a light page, set `color-scheme: dark` on it and every token follows.

## Colour

| Token | Use |
|---|---|
| `--bg`, `--surface`, `--sunk` | Page, raised panel, recessed area |
| `--deep` | The deepest ground on the website. Pair it with `color-scheme: dark` |
| `--ink`, `--ink-2` | Text, secondary text |
| `--line` | Dividers. Decorative: never the only edge of a control |
| `--accent`, `--on-accent` | Cobalt. You can act here, or OpenDive is acting |
| `--wait-fill`, `--on-wait`, `--wait-text` | Buoy yellow. OpenDive is waiting for you, and nothing else |
| `--ok`, `--error` | A checked result, a failure |

- Colour never carries a state alone. Pair it with an icon and a word.
- Yellow is the one colour people must trust at a glance. Never use it for decoration in the interface. In artwork, yellow is OpenDive's cursor and the light on the horizon.

## Type

| Family | Where |
|---|---|
| Literata 400 | Website headlines and onboarding titles only |
| Hanken Grotesk 400, 500, 650 | Everything else |
| Spline Sans Mono | Timings, keys, costs, code. Turn on tabular figures |

- App: 12, 13, 14 (body), 16, 20, 28 px at line height 1.4.
- Website: `--site-*` tokens. Body 17 px at 1.55, measure 62ch at most. Headlines at line height 1.02 to 1.1, tracking -0.02em.
- Sentence case everywhere. No small label above a heading.

## Space and shape

- 4 px base, `--space-1` to `--space-9`.
- Website: 12 columns, 1160 px at most, left-aligned, split 5/7.
- Radius: 6 controls, 10 cards, 14 windows. Pills only for the status pill and the countdown.
- One edge per surface: a 1 px line, or `--shadow-float` if it floats. Not both.

## Motion

- 90 ms press, 160 ms state change, 240 ms enter, with `--ease`. Move only transform and opacity.
- Stop and Cancel take effect at once. Nothing animates before the effect.
- Loops run only while listening or thinking. An error shakes once.
- The website moves the cursor and nothing else of note. In the hero it drags four scattered windows into place, once, in under five seconds. In the four steps it follows the scroll, and the sun rises and sets with the page. Native scrolling only.
- With reduced motion nothing moves. Pictures show their finished state, and shape and text still show the state.

## Marks

| File | Use |
|---|---|
| `design/brand/mark.svg` | The mark, in `currentColor` |
| `design/brand/wordmark.svg` | Mark and name, outlined, in `currentColor` |
| `design/brand/app-icon.svg` | App, installer and favicon source |
| `design/tray/*.svg` | Tray icon per state |

The mark is a sonar ring with a dot, and a pointer leaving through the gap. Keep a clear space of one dot around it. Do not rotate, outline or recolour it outside the tokens.

| State | Tray shape | Tile |
|---|---|---|
| Idle | The mark | Grey |
| Listening | Dot with sound rings | Cobalt |
| Acting | Pointer | Cobalt |
| Waiting for you | Two bars | Buoy yellow |
| Error | Exclamation mark | Red |

The tray files use fixed hex values, because tray renderers cannot read CSS variables. They sit on a filled tile so they read on light and dark taskbars.

## Illustration

Flat printed ink: navy outlines, cobalt and slate-blue fills, pale ice-blue skin, a little hatching. No glow on objects, 3D or photos.

- People are seen from behind or the side, and their faces have no detail.
- The person and the land are generated, cut out, and sit on a CSS sky. Windows, cursors and paths are SVG in `site/index.html`, so they can move and follow the tokens.
- App windows are Windows windows: minimise, maximise and close as plain marks at the right. Their contents are grey bars, never a copy of a real app.
- Your pointer is the ink colour. OpenDive's is yellow. A dashed one is only planned.
- Each generated piece has a light and a dark version and a closer crop for phones. Prompts are in `design/assets/prompts.md`. No text in generated art.

Never draw a fake screenshot or a fake recording. Proof is a real run or an empty slot.

## Words

Plain and short. Say what happens: "Press Esc twice to stop", not "robust safety controls". Errors name the problem, then the fix. Use the terms in `GLOSSARY.md`. Numbers appear only if we measured them.
