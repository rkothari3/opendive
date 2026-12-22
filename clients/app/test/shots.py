"""Screenshots of every UI state, light and dark, in headless Chromium.

Serves ui/ on a loopback port and fakes `window.__TAURI__`, so no app, brain or key is needed
and no window opens. Also fails on page errors, CSP violations and horizontal overflow.

    python clients/app/test/shots.py OUT_DIR [name-filter]
"""

import functools
import http.server
import json
import math
import sys
import threading
from pathlib import Path

from playwright.sync_api import sync_playwright

UI = Path(__file__).parents[1] / "ui"
CONF = json.loads((UI.parent / "tauri.conf.json").read_text("utf8"))
CSP = CONF["app"]["security"]["csp"]

FAKE = """
window.calls = []; window.handlers = {}; window.replies = %s;
window.__TAURI__ = {
  core: { invoke: async (name, args) => { calls.push([name, args]);
    if (name === "send" && replies.refuse) throw replies.refuse;
    if (replies[name] === "never") return new Promise(() => {});
    if (replies[name]?.fails) throw replies[name].fails;
    return structuredClone(replies[name] ?? null); } },
  event: { listen: async (name, fn) => { (handlers[name] ??= []).push(fn); return () => {}; } },
  webviewWindow: { getCurrentWebviewWindow: () => ({ label: "%s" }) },
};
window.fire = (name, payload) => (handlers[name] ?? []).forEach((fn) => fn({ payload }));
"""

SETTINGS = {
    "buddy": True, "buddySpeed": "", "followCursor": True, "careful": False, "drawing": True, "drawVisible": False, "talkKey": "Ctrl+Alt+Space", "boxKey": "Ctrl+Shift+Space", "provider": "",
    "model": "", "serverUrl": "", "brainUrl": "", "handsFree": False, "live": True, "speak": True, "headphones": False,
    "speech": "", "language": "", "microphone": "", "voice": "", "voiceRate": 1,
    "keepHistory": True, "checkUpdates": True, "budgetUsd": None, "excluded": ["1Password", "Bitwarden", "KeePass", "KeePassXC", "LastPass", "Dashlane"],
    "confirmRisky": True, "caution": "", "confirmS": 60, "pointer": "", "pauseMs": 300, "mode": "background", "driveConsent": False,
    "accepted": ["Google"], "onboarded": True,
}  # fmt: skip
KEYS = {"GEMINI_API_KEY": "saved", "OPENAI_API_KEY": "missing", "ANTHROPIC_API_KEY": "missing", "OPENROUTER_API_KEY": "environment",
        "AI_GATEWAY_API_KEY": "missing", "DEEPSEEK_API_KEY": "missing", "OPENAI_COMPATIBLE_API_KEY": "missing"}  # fmt: skip


def snap(settings=None, **more):
    base = {
        "settings": SETTINGS | (settings or {}), "keys": KEYS, "planner": "gemini:gemini-3.8-flash", "recipients": ["Google"],
        "unaccepted": [], "covered": True, "autostart": False, "shortcutProblem": None, "talkOpensLive": True, "defaultKeys": {"talkKey": "Ctrl+Alt+Space", "boxKey": "Ctrl+Shift+Space"}, "version": "0.2.0", "restartNeeded": False, "demo": False,
    }  # fmt: skip
    return base | more


NEW = snap({"accepted": None, "onboarded": False}, keys=dict.fromkeys(KEYS, "missing"), planner=None, recipients=[], covered=False)


def ev(kind, **data):
    return ["opendive", {"type": kind, **data}]


def step(i, text, state, **more):
    return ev("step", id=str(i), text=text, state=state, **more)


READY = ev("connection", state="ready")
OPENED = ["shell", {"type": "opened", "app": "Notepad"}]
TASK = ev("task", id=1, title="Rename the newest screenshot to invoice.png", state="running")
STEPS = [
    step(1, "Open the Downloads folder", "done", seconds=0.8),
    step(2, "Select the newest screenshot", "done", seconds=0.4),
]
COST = ev("usage", taskId=1, provider="gemini", model="m", inputTokens=1, cachedTokens=0, outputTokens=1, costUsd=0.0021, sessionCostUsd=0.0021)
CONFIRM = ev("confirm", id="c1", summary="Delete the old copy of invoice.png", countdownS=20, rect=[420, 380, 320, 28])
LONG = "Delete every message from the newsletter sender in the Promotions folder, including the ones you already archived last week"
ANSWER = "The newest screenshot is now invoice.png. The old copy is in the Recycle Bin."

BAR = (440, 560)
SHOTS = {
    "bar-starting": ("index.html", "bar", BAR, snap(), []),
    "bar-no-model": ("index.html", "bar", BAR, NEW, []),
    "bar-idle": ("index.html", "bar", BAR, snap(), [READY, OPENED]),
    "bar-update": ("index.html", "bar", BAR, snap(update={"version": "0.3.0", "notes": "https://github.com"}), [READY, OPENED]),
    "bar-demo": ("index.html", "bar", BAR, snap({"provider": "fake", "mode": "dry-run"}, planner="fake:demo", recipients=[]), [READY, OPENED]),
    "bar-drive-consent": ("index.html", "bar", BAR, snap(), [READY, OPENED], "document.querySelector('[value=drive]').click()"),
    "bar-listening": ("index.html", "bar", BAR, snap(), [READY, OPENED, ["shell", {"type": "talk", "on": True}], ev("transcript", who="you", text="Rename the newest", final=False)]),
    "bar-live": ("index.html", "bar", BAR, snap(), [READY, ev("live", on=True, provider="gemini-live")]),
    "bar-speaking": ("index.html", "bar", BAR, snap(), [READY, TASK, ev("task", id=1, title="t", state="done", result=ANSWER), ["shell", {"type": "speaking", "on": True}]]),
    "bar-thinking": ("index.html", "bar", BAR, snap(), [READY, TASK]),
    "bar-acting": ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *STEPS, step(3, "Type the new name", "started")]),
    "bar-confirm": ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *STEPS, CONFIRM]),
    "bar-done": ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *STEPS, ev("task", id=1, title="t", state="done", result=ANSWER)]),
    "bar-waiting": ("index.html", "bar", BAR, snap(), [READY, OPENED, ev("task", id=2, title="Book a table for Friday", state="queued"), ev("task", id=3, title=LONG, state="queued")]),
    "bar-stopped": ("index.html", "bar", BAR, snap(), [READY, TASK, *STEPS, ev("takeover", by="mouse")]),
    "bar-error": ("index.html", "bar", BAR, snap(), [READY, TASK, STEPS[0], step(2, "Select the newest screenshot", "failed", detail="The list did not react to the click.", seconds=1.2), ev("error", code="missing_key", message="No key for OpenAI speech to text.")]),
    "bar-lost": ("index.html", "bar", BAR, snap(), [ev("connection", state="lost", detail="The brain keeps stopping (exit code: 1).")]),
    "bar-long": ("index.html", "bar", BAR, snap(), [READY, ev("task", id=1, title=LONG, state="running"), *[step(i, LONG if i == 3 else f"Open message {i}", "done", seconds=0.3) for i in range(12)], ev("confirm", id="c", summary=LONG, countdownS=60)]),
}

SHOTS["bar-waiting-removed"] = (*SHOTS["bar-waiting"], """(() => {
  document.querySelector('#waiting-list li:first-child button:last-child').focus();
  fire('opendive', {type: 'task', id: 2, title: 't', state: 'stopped'});
  if (!document.activeElement.closest('#waiting-list')) console.error('the keyboard left the waiting list');
})()""")

MANY = [step(i, f"Open the menu {i}", "done", seconds=0.4) for i in range(1, 5)] + [step(5, "Type the new name", "started")]
LONG_ANSWER = "The newest screenshot is now invoice.png. The old copy is in the Recycle Bin, so you can restore it from there if you need it again later."
SHOTS["bar-acting-many"] = ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *MANY])
SHOTS["bar-steps-open"] = ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *MANY], "document.querySelector('#steps-toggle').click()")
SHOTS["bar-steps-open-long"] = ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *[step(i, f"Open message {i}", "done", seconds=0.3) for i in range(1, 12)], step(12, "Type the new name", "started")], "document.querySelector('#steps-toggle').click()")
SHOTS["bar-done-long"] =("index.html", "bar", BAR, snap(), [READY, TASK, COST, *STEPS, ev("task", id=1, title="t", state="done", result=LONG_ANSWER)])
SHOTS["bar-done-open"] = ("index.html", "bar", BAR, snap(), [READY, TASK, COST, *STEPS, ev("task", id=1, title="t", state="done", result=LONG_ANSWER)], "document.querySelector('#outcome .said-row .button').click()")

SCREEN = (1100, 640)
RECT = {"x": 420, "y": 300, "w": 260, "h": 32}


def over(kind, **data):
    return ["overlay", {"type": kind, **data}]


CURSOR = ["cursor", [380, 240]]
RUNNING = over("task", id=1, title="t", state="running")
for name, events in {
    "overlay-idle": [CURSOR],
    "overlay-listening": [CURSOR, ["shell", {"type": "talk", "on": True}], over("transcript", who="you", text="Rename the newest screenshot", final=False)],
    "overlay-speaking": [["cursor", [380, 240]], over("live", on=True), ["shell", {"type": "speaking", "on": True}]],
    "overlay-thinking": [CURSOR, RUNNING],
    "overlay-acting": [CURSOR, RUNNING, over("step", id="1", text="Select the newest screenshot", state="started", rect=RECT)],
    "overlay-confirm": [CURSOR, RUNNING, over("confirm", id="c", summary="x", countdownS=20, rect=RECT)],
    "overlay-ink": [CURSOR, RUNNING, over("ink", id="a", op="circle", points=[[640, 120], [760, 170]]), over("ink", id="b", op="step", step=1, points=[[780, 130]], text="Open this menu"),
                    over("ink", id="c", op="arrow", points=[[300, 500], [500, 420]]), over("ink", id="d", op="step", step=2, points=[[510, 420]], text="Then choose Export"),
                    over("ink", id="e", op="marker", points=[[100, 560], [420, 560]]), over("ink", id="gone", op="box", points=[[10, 10], [90, 90]]), over("ink", id="gone", op="erase", points=[]),
                    over("ink", id="f", op="answer", points=[[640, 260]], text="## To export\n- **File**, then Export\n- Pick `PNG`")],
}.items():
    SHOTS[name] = ("overlay.html", "overlay-0", SCREEN, snap(), events)
SHOTS["overlay-ink-apart"] = ("overlay.html", "ink-0", SCREEN, snap({"drawVisible": True}), SHOTS["overlay-ink"][4])

MAIN = (860, 620)
for page in ("history", "routines", "memory", "general", "voice", "accounts", "models", "safety", "shortcuts", "privacy", "about"):
    SHOTS[f"main-{page}"] = ("main.html#" + page, "main", MAIN, snap(), [])
CLICK = "document.querySelector('%s').click()"
NEXT = CLICK % "footer .main"
SHOTS["main-history-open"] = ("main.html#history", "main", MAIN, snap(), [], CLICK % "summary")
SHOTS["main-models-chosen"] = ("main.html#models", "main", MAIN, snap({"provider": "openai"}, planner=None), [])
SHOTS["main-privacy-new"] = ("main.html#privacy", "main", MAIN, snap(recipients=["Google", "OpenAI"], unaccepted=["OpenAI"], covered=False), [])
SHOTS["main-shortcuts-taken"] = ("main.html#shortcuts", "main", MAIN, snap(shortcutProblem="Another app already uses Ctrl+Alt+Space. Pick a different shortcut."), [], CLICK % ".recorder")
ASK = "[...document.querySelectorAll('#page .switch')][1].click()"
SHOTS["main-safety-stop-asking"] = ("main.html#safety", "main", MAIN, snap(), [], ASK)
SHOTS["main-safety-not-asking"] = ("main.html#safety", "main", MAIN, snap({"confirmRisky": False}), [])
SHOTS["main-small"] = ("main.html#models", "main", (640, 480), snap({"provider": "gemini"}), [])
OUT = {"openrouter": False, "chatgpt": False, "codex": "signedOut"}
SHOTS["main-accounts-checking"] = ("main.html#accounts", "main", MAIN, snap() | {"_": {"get_accounts": "never"}}, [])
SHOTS["main-accounts-waiting"] = ("main.html#accounts", "main", MAIN, snap() | {"_": {"get_accounts": OUT, "sign_in": "never"}}, [], CLICK % "#a-chatgpt")
SHOTS["main-accounts-failed"] = ("main.html#accounts", "main", MAIN, snap() | {"_": {"get_accounts": OUT, "sign_in": {"fails": "ChatGPT sign-in was not approved. Nothing was saved."}}}, [], CLICK % "#a-chatgpt")
SHOTS["main-accounts-out"] = ("main.html#accounts", "main", MAIN, snap(), [], CLICK % "#a-openrouter")
SHOTS["main-models-server"] = ("main.html#models", "main", MAIN, snap({"provider": "openai-compatible"}, planner=None), [])
SHOTS["main-models-gateway"] = ("main.html#models", "main", MAIN, snap({"provider": "vercel"}, planner=None), [])
SHOTS["main-routines-none"] = ("main.html#routines", "main", MAIN, snap() | {"_": {"get_library": {"library": {"memoryOn": True, "memory": "", "routines": []}, "commands": []}}}, [])
SHOTS["main-routines-new"] = ("main.html#routines", "main", MAIN, snap() | {"_": {"save_routine": {"fails": "Another routine has that name."}}}, [], CLICK % "#new-routine")
SHOTS["main-routines-edit"] = ("main.html#routines", "main", MAIN, snap(), [], CLICK % "[aria-label^=Edit]")
SHOTS["main-routines-delete"] = ("main.html#routines", "main", MAIN, snap(), [], CLICK % ".sure button")
SHOTS["main-memory-edit"] = ("main.html#memory", "main", MAIN, snap(), [], "[...document.querySelectorAll('.setting button')].find((b) => b.textContent === 'Edit').click()")
SHOTS["main-memory-full"] = ("main.html#memory", "main", (860, 1250), snap(), [])
SHOTS["main-general-full"] = ("main.html#general", "main", (860, 900), snap(), [])
SHOTS["overlay-corner"] = ("overlay.html", "overlay-0", SCREEN, snap({"followCursor": False}), SHOTS["overlay-idle"][4])
SHOTS["main-voice-full"] = ("main.html#voice", "main", (860, 1250), snap({"speech": "whisper:small", "microphone": "gone", "voiceRate": 1.3}), [])
SHOTS["main-voice-download"] = ("main.html#voice", "main", (860, 1250), snap({"speech": "whisper:small"}) | {"_": {"install_speech_model": "never"}}, [], "document.getElementById('d-whisper:small').click()", "fire('speechModel', {model: 'whisper:small', progress: 0.42})")
SHOTS["main-voice-without"] = ("main.html#voice", "main", MAIN, snap({"speech": "parakeet:v3"}) | {"_": {"get_speech_models": {"available": False, "installed": []}}}, [])
SHOTS["main-history-replay"] = ("main.html#history", "main", MAIN, snap(), [], CLICK % "summary", "[...document.querySelectorAll('.detail button')][1].click()")
SHOTS["main-history-routine"] = ("main.html#history", "main", MAIN, snap(), [], CLICK % "summary", "[...document.querySelectorAll('.detail button')][2].click()")
SHOTS["main-small-routines"] = ("main.html#routines", "main", (640, 480), snap(), [])
SHOTS["main-small-voice"] = ("main.html#voice", "main", (640, 480), snap({"speech": "parakeet:v3"}), [])
SHOTS["main-accounts-no-brain"] = ("main.html#accounts", "main", MAIN, snap() | {"_": {"get_accounts": {"fails": "OpenDive could not start its brain (program not found)."}}}, [])
FIRST = snap({"onboarded": False})
SHOTS["setup-1"] = ("main.html#setup", "main", MAIN, NEW, [])
DEMO = {"provider": "fake", "mode": "dry-run", "onboarded": False}
BACK = CLICK % "footer .button:not(.main)"
SHOTS["setup-1-demo"] = ("main.html#setup", "main", MAIN, snap(DEMO, planner="fake:demo", recipients=[], keys=dict.fromkeys(KEYS, "missing")), [], NEXT, BACK)
SHOTS["setup-3-demo"] = ("main.html#setup", "main", MAIN, snap(DEMO, planner="fake:demo", recipients=[]), [])
SHOTS["setup-2"] = ("main.html#setup", "main", MAIN, snap({"accepted": None, "onboarded": False}, covered=False, unaccepted=["Google"]), [])
SHOTS["setup-3"] = ("main.html#setup", "main", MAIN, FIRST, [])
SHOTS["setup-3-drive"] = ("main.html#setup", "main", MAIN, FIRST, [], NEXT, NEXT, CLICK % "#m-drive")
SHOTS["setup-4"] = ("main.html#setup", "main", MAIN, FIRST, [], NEXT)
SHOTS["setup-4-blocked"] = ("main.html#setup", "main", MAIN, FIRST | {"_": {"get_access": {"microphone": "blocked"}}}, [], NEXT)
SHOTS["main-shortcuts-changed"] = ("main.html#shortcuts", "main", MAIN, snap({"talkKey": "F9"}), [])
SHOTS["setup-5"] = ("main.html#setup", "main", MAIN, FIRST, [], NEXT, NEXT)
SHOTS["setup-6"] = ("main.html#setup", "main", MAIN, FIRST, [], NEXT, NEXT, NEXT)
SHOTS["main-models-checked"] = ("main.html#models", "main", MAIN, snap(), [], CLICK % "[aria-label^=Check]")
SHOTS["main-models-refused"] = ("main.html#models", "main", MAIN, snap() | {"_": {"check_key": {"fails": "The provider does not accept this key."}}}, [], CLICK % "[aria-label^=Check]")
SHOTS["main-about-update"] = ("main.html#about", "main", MAIN, snap(update={"version": "0.3.0", "notes": "https://github.com"}), [])
SHOTS["main-about-restart"] = ("main.html#about", "main", MAIN, snap({"brainUrl": "ws://127.0.0.1:8765/v1/session"}, restartNeeded=True), [])
SHOTS["main-voice-handsfree"] = ("main.html#voice", "main", MAIN, snap({"live": False, "handsFree": True}, talkOpensLive=False), [])
SHOTS["main-about-report"] = ("main.html#about", "main", MAIN, snap(), [], "[...document.querySelectorAll('#page button')].at(-1).click()")
SHOTS["confirm"] = ("confirm.html", "confirm", (360, 112), snap(), [TASK, CONFIRM])
SHOTS["confirm-long"] = ("confirm.html", "confirm", (360, 112), snap(), [TASK, ev("confirm", id="c", summary=LONG, countdownS=60)])


def serve():
    class Handler(http.server.SimpleHTTPRequestHandler):
        def end_headers(self):
            self.send_header("Content-Security-Policy", CSP)
            super().end_headers()

        def log_message(self, *_):
            pass

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), functools.partial(Handler, directory=UI))
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server.server_port


def main(out, only=""):
    out = Path(out)
    out.mkdir(parents=True, exist_ok=True)
    port = serve()
    problems = []
    sizes = []
    with sync_playwright() as p:
        browser = p.chromium.launch()
        for name, (page_name, label, (w, h), snapshot, events, *script) in SHOTS.items():
            if only not in name:
                continue
            for scheme in ("light", "dark"):
                page = browser.new_page(viewport={"width": w, "height": h}, color_scheme=scheme, device_scale_factor=1.5)
                page.on("pageerror", lambda e, n=name: problems.append(f"{n}: {e}"))
                page.on("console", lambda m, n=name: m.type == "error" and problems.append(f"{n}: {m.text}"))
                replies = {"get_snapshot": snapshot, "get_history": HISTORY, "save_prefs": snapshot} | ANSWERS | snapshot.get("_", {})
                page.add_init_script(FAKE % (json.dumps(replies), label))
                page.goto(f"http://127.0.0.1:{port}/{page_name}")
                page.wait_for_timeout(250)
                for event, payload in events:
                    page.evaluate("([n, p]) => fire(n, p)", [event, payload])
                for s in script:
                    page.evaluate(s)
                    page.wait_for_timeout(50)
                page.wait_for_timeout(350)
                if label == "main" and not script and page.evaluate("document.getElementById('page').scrollTop > 0 || !!document.activeElement?.matches('input, textarea')"):
                    problems.append(f"{name}: scrolled or took focus on load")
                if page.evaluate("document.documentElement.scrollWidth > innerWidth"):
                    problems.append(f"{name}: wider than its window")
                page.evaluate("document.documentElement.style.background = \"light-dark(#b9c4cf, #39424c)\"") if label != "main" else None
                clip = None
                if label in ("bar", "confirm"):
                    # The app fits the window to this height (fit_bar / confirm size), so shoot exactly that.
                    box = page.evaluate("(document.getElementById('bar') ?? document.querySelector('.confirm-window')).getBoundingClientRect().height")
                    clip = {"x": 0, "y": 0, "width": w, "height": min(h, math.ceil(box))}
                    sizes.append(f"{name}: {w}x{clip['height']} (was {w}x{h})")
                page.screenshot(path=out / f"{name}-{scheme}.png", clip=clip)
                page.close()
        browser.close()
    print("\n".join(sorted(set(sizes))))
    print("\n".join(problems) or "no page problems")
    return bool(problems)


DAY = 1765900000000
HISTORY = [
    {"at": DAY, "title": "Rename the newest screenshot to invoice.png", "state": "done", "result": ANSWER, "seconds": 18.2, "waited": 6.1, "costUsd": 0.0021,
     "routine": {"request": "Rename the newest screenshot to invoice.png", "target": "File Explorer", "steps": [{"action": "press", "role": "AXButton", "label": "Downloads"}, {"action": "plan"}, {"action": "type", "role": "AXTextField", "label": "Search", "word": 4}]},
     "steps": [{"text": "Open the Downloads folder", "ok": True, "detail": None, "seconds": 0.8}, {"text": "Select the newest screenshot", "ok": False, "detail": "The list did not react to the click", "seconds": 1.2}]},
    {"at": DAY - 4_000_000, "title": LONG, "state": "failed", "result": "The model took too long to answer.", "steps": [], "seconds": 125, "waited": 0, "costUsd": None},
    {"at": DAY - 90_000_000, "title": "Find the train times to Savannah", "state": "stopped", "result": None, "steps": [], "seconds": 9.1, "waited": 0, "costUsd": 0.14},
]  # fmt: skip

ANSWERS = {
    "get_access": {"microphone": "ok"},
    "check_key": None,
    "run_doctor": "opendive 0.2.0 doctor\n\nProvider keys (env var names only, values never printed):\n  gemini             found in Windows Credential Manager\n  openai             missing (OPENAI_API_KEY)\n\nTo fix (1):\n  1. Voice: install a speech model.",
    "get_accounts": {"openrouter": True, "chatgpt": False, "codex": "ready"},
    "sign_out": "Removed the OpenRouter key from this PC. To cancel it, delete it at https://openrouter.ai/keys.",
    "list_models": [{"id": "google/gemini-3.8-flash", "name": "Gemini 3.8 Flash", "tested": True}, {"id": "openai/gpt-6.1-terra", "name": "GPT-6.1 Terra", "tested": False}],
    "get_library": {"commands": [], "library": {"memoryOn": True, "memory": "I write in British English. My invoices are in Documents, under Work.", "routines": [
        {"name": "Morning list", "on": True, "plan": {"request": "Write today's date and an empty shopping list", "target": "Notepad", "steps": [{"action": "plan"}]}},
        {"name": "Tidy the newest screenshots", "on": False, "plan": {"request": LONG, "target": "File Explorer", "steps": [{"action": "plan"}]}}]}},
    "get_notes": {"ok": True, "error": None, "app": None, "enabled": True, "apps": {"Outlook": ["Sign emails with Best, Sam", "Keep replies under five lines"], "Excel": ["Use commas, never semicolons"]}},
    "get_audio": {"microphones": [{"id": "m1", "name": "Microphone Array (Realtek Audio)"}], "voices": [{"id": "v1", "name": "Microsoft Zira"}, {"id": "v2", "name": "Microsoft David"}]},
    "get_speech_models": {"available": True, "installed": ["parakeet:v3"]},
}  # fmt: skip

if __name__ == "__main__":
    sys.exit(main(*sys.argv[1:]))
