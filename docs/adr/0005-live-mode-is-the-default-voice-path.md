# Live mode is the default voice path

Status: accepted

Live mode runs a realtime model (Gemini Live by default, set by `live_provider`) that hears the user and acts on the screen. The planner loop on a text model stays as the second path for long or multi-app jobs. We chose Live because it measured 1.4 s from voice to first Action against 4.1 s for the planner, 5 of 5 runs each (commit 35fc568). The planner stays because Live hands it long or multi-app jobs.
