# Benchmarks

Speed and cost of OpenDive on a real Windows laptop. These numbers come from one machine and one network, so yours will differ.

## Real apps (2026-12-17)

Eleven jobs on a real Windows 11 laptop, run by `python -m qa`, each recorded and checked (files, app state, and a frame review for the mail and shop jobs). Every job passed two runs in a row; the figures are the average of those two runs, from the request to the end of the run. Planner gemini-3.8-flash, decider gemini-3.5-flash-lite, with an API key. Times include opening the app.

| Job | Seconds | Model cost |
|---|---:|---:|
| Calculator: square root of 2 times 10 | 9.1 | $0.009 |
| Clock: start a 10 minute timer | 8.2 | $0.006 |
| Night light: on, then off | 8.8 | $0.006 |
| File Explorer: drag a file into a folder | 10.4 | $0.008 |
| Word: bold line and three bullets, save | 16.4 | $0.018 |
| Excel: sales table with a SUM, save | 36.1 | $0.014 |
| Paint: draw a house, save | 27.8 | $0.027 |
| VS Code: write and run FizzBuzz | 32.3 | $0.020 |
| Wikipedia to Excel: five tallest buildings, save | 62.8 | $0.045 |
| Amazon: read a price, buy nothing | 12.5 | $0.011 |
| Gmail: write a draft, send nothing | 31.5 | $0.026 |

Raw runs: `runs/qa/` on the test machine (not committed; they show the desktop).

### Voice to first action

`opendive bench live --runs 5 --planner gemini:gemini-3.8-flash` on 2026-12-17: the fixture app in background mode, a recorded spoken request ("Type Jev, J E V, in the Name field." then "Then press the Press me button.") sent through the client's audio path. Medians of 5 runs.

| | Live voice (gemini-4-live) | Planner (speech to text, then gemini-3.8-flash) |
|---|---:|---:|
| Runs verified | 5 of 5 | 5 of 5 |
| End of speech to first action | 1.4 s | 4.1 s |
| End of speech to job done | 3.1 s | 4.1 s |
| Cost per run | $0.007 | $0.003 |

Not measured: a real microphone and a person speaking. The recording takes the same path a microphone does.

### Typed request to first action

`opendive bench live --runs 5 --modes typed` and `--modes typed-planner` on 2026-12-18: the same fixture and request, typed instead of spoken ("Type Jev in the Name field. Then press the Press me button."). Typed via Live sends the text into a running gemini-4-live session; the planner run has Live off. Times start when the text is sent. Medians of 5 runs each.

| | Typed via Live (gemini-4-live) | Typed via Planner (gemini-3.8-flash) |
|---|---:|---:|
| Runs verified | 5 of 5 | 5 of 5 |
| Typed to first action | 4.2 s | 3.1 s |
| Typed to job done | 10.5 s | 3.3 s |
| Cost per run | $0.008 | $0.003 |

Typed text stays on the planner by default (`typed_via_live = false`). Live answered in about 0.8 s, but its first click waited on a model pick between interface elements and the safety check, and its "Press me" target missed and was retried in 4 of 5 runs. Spoken requests start sooner because Live begins acting during the second sentence.

