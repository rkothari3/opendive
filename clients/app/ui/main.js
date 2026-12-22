import { $, h, icon, invoke, markSvg, on } from "./dom.js";
import { DEMO_LINE, DRIVE_CONSENT, MODES, PROVIDERS, demoBlocks, list, missing, sharing, whyFailed } from "./copy.js";
import { morePages } from "./pages.js";
import { asks, duration, keycaps, money, shortcutOf } from "./state.js";

const PAGES = [
  ["history", "History"], ["routines", "Routines"], ["memory", "Memory"], null,
  ["general", "General"], ["voice", "Voice"], ["accounts", "Accounts"], ["models", "Models"], ["safety", "Safety"],
  ["shortcuts", "Shortcuts"], ["privacy", "Privacy"], ["about", "About"],
];

let snap = await invoke("get_snapshot");
let page = "general";
let step = 0;
let problem = "";
let recording = null;
let wantsDrive = false;
let stopAsking = false;

async function ask(name, args) {
  try {
    const answer = await invoke(name, args);
    if (answer?.settings) snap = answer;
    if (!/^(get|list)_/.test(name)) problem = "";
    return answer ?? true;
  } catch (why) {
    problem = why.message ?? String(why);
    return false;
  }
}
async function act(name, args) {
  const done = await ask(name, args);
  draw();
  return done;
}

const PREFS = ["buddy", "buddySpeed", "followCursor", "careful", "drawing", "drawVisible", "confirmRisky", "talkKey", "boxKey", "provider", "model", "serverUrl", "brainUrl", "live", "speak", "speech", "language", "microphone", "voice", "voiceRate", "headphones", "handsFree", "keepHistory", "checkUpdates", "budgetUsd", "excluded", "caution", "confirmS", "pointer", "pauseMs"];
const savePrefs = (change) => act("save_prefs", { prefs: { ...Object.fromEntries(PREFS.map((k) => [k, snap.settings[k]])), ...change } });
const send = (command) => act("send", { command });


function setting(name, line, control) {
  control.id ||= `c-${name}`;
  return h("div", { class: "setting" }, h("label", { for: control.id }, name), line && h("small", {}, line), h("div", { class: "control" }, control));
}
const toggle = (name, line, checked, change) =>
  setting(name, line, h("input", { type: "checkbox", role: "switch", class: "switch", checked, onchange: (e) => change(e.target.checked) }));
const choices = (all, now, change) => h("select", { class: "field wide", onchange: (e) => change(e.target.value) },
  all.map(([value, name]) => h("option", { value, selected: String(value) === String(now) }, name)));
const button = (text, onclick, kind = "") => h("button", { class: `button ${kind}`, type: "button", onclick }, text);
const caps = (text) => h("span", { class: "keys" }, keycaps(text).map((k) => h("kbd", {}, k)));
const notice = (text) => text && h("div", { class: "notice", role: "alert" }, icon("alert"), h("p", { class: "text" }, text));

const checked = {};
async function checkKey(p) {
  checked[p.id] = "busy";
  draw();
  try {
    await invoke("check_key", { provider: p.id });
    checked[p.id] = "ok";
  } catch (e) {
    checked[p.id] = String(e);
  }
  draw();
}

const KEY_STATE = { saved: "Saved", environment: "From your environment", missing: "Not set" };

function keyRow(p) {
  const state = snap.keys[p.key];
  const check = checked[p.id];
  const input = h("input", {
    class: "field grow", type: "password", autocomplete: "off", spellcheck: "false", "aria-label": `${p.name} API key`,
    placeholder: state === "missing" ? "Paste your key" : "Paste a new key to replace it",
  });
  const save = (e) => {
    e.preventDefault();
    const key = input.value;
    input.value = "";
    delete checked[p.id];
    act("save_key", { name: p.key, key });
  };
  return h("form", { class: "setting key", onsubmit: save },
    h("span", {}, p.name),
    h("div", { class: "control" },
      h("span", { class: `state ${state === "missing" ? "" : "good"}`, role: "status" }, state !== "missing" && icon("check"), check === "ok" ? "Works" : KEY_STATE[state]),
      state !== "missing" && p.kind === "key" && h("button", { class: "button", type: "button", disabled: check === "busy", "aria-label": `Check the ${p.name} key`, onclick: () => checkKey(p) }, check === "busy" ? "Checking" : "Check")),
    check && check !== "ok" && check !== "busy" && h("div", { class: "under" }, notice(check)),
    state !== "environment" && h("div", { class: "under" }, input, h("button", { class: "button" }, "Save"),
      state === "saved" && button("Remove", () => act("remove_key", { name: p.key }), "danger"),
      state === "missing" && p.kind !== "server" && button("Get a key", () => act("open_key_page", { name: p.key }))));
}

function recorder(which) {
  const active = recording === which;
  return h("button", {
    class: `button recorder ${active ? "on" : ""}`, type: "button", id: `r-${which}`,
    onclick: () => {
      if (recording) return;
      recording = which;
      invoke("record_shortcut", { active: true });
      draw();
    },
    onkeydown: (e) => {
      if (recording !== which) return;
      e.preventDefault();
      const { text, done } = shortcutOf(e);
      if (e.key === "Escape") { stopRecording(); draw(); }
      else if (done) { stopRecording(); savePrefs({ [which]: text }); }
      else e.currentTarget.textContent = `${text}+`;
    },
  }, active ? "Press the keys" : caps(snap.settings[which]));
}

function stopRecording() {
  if (recording) invoke("record_shortcut", { active: false });
  recording = null;
}

function sure(label, question, yes, action) {
  const row = h("span", { class: "sure" });
  const rest = () => row.replaceChildren(first);
  const first = button(label, () => {
    const keep = button("Keep", () => { rest(); first.focus(); });
    row.replaceChildren(h("span", { role: "alert" }, question), keep, button(yes, action, "danger"));
    keep.focus();
  });
  rest();
  return row;
}

const shortcutRows = () => [
  setting("Talk", snap.talkOpensLive ? "Press to start a conversation. Press again to cut in." : snap.settings.handsFree ? "Press to start listening. Press again to stop." : "Hold while you speak, then let go.", recorder("talkKey")),
  setting("Command box", "Opens the command box. Press again to hide it.", recorder("boxKey")),
];
let access = null;
let accessAsked = false;
async function readAccess() {
  accessAsked = true;
  access = (await ask("get_access")) || access;
  draw();
}
addEventListener("focus", () => { if (accessAsked) readAccess(); });
const MICROPHONE = {
  ok: "Allowed.",
  none: "Windows finds no microphone. You can still type.",
  blocked: "Windows blocks it. Turn on microphone access, and \"Let desktop apps access your microphone\" below it.",
};
function accessRows() {
  if (!accessAsked) readAccess();
  if (!access) return h("p", { class: "quiet" }, "Checking");
  const row = (good, name, line, control) => setting(name, line, control || h("span", { class: `state ${good ? "good" : ""}` }, good && icon("check"), good ? "Ready" : "Off"));
  const microphone = access.microphone;
  return h("div", {},
    row(true, "See the screen", "Windows needs no permission for this."),
    row(microphone === "ok", "Hear you", MICROPHONE[microphone], microphone === "blocked" && button("Open Windows settings", () => act("open_microphone_settings"))),
    row(snap.settings.driveConsent, "Use your mouse and keyboard", snap.settings.driveConsent ? "On." : "Off until you turn on Drive mode."),
    h("p", { class: "quiet" }, "Admin programs are out of reach. Windows blocks it."));
}
const autostart = () => toggle("Start with Windows", "Starts in the tray.", snap.autostart, (on) => act("set_autostart", { on }));

const sharePanel = () => h("div", { class: "panel" }, h("p", {}, sharing(snap.recipients)));


const more = morePages({
  get snap() { return snap; },
  get page() { return page; },
  act, ask, button, caps, draw: () => draw(), go: (to) => go(to), keyRow, notice, savePrefs, setting, sure, toggle,
  tell: (command) => invoke("send", { command }).catch(() => {}),
});

let doctor = "";
let updating = false;
const updateLine = () => snap.update?.version
  ? `OpenDive ${snap.update.version} is ready. Installing closes OpenDive.`
  : snap.update?.message ?? "Check for a newer version.";

async function runUpdate(command) {
  updating = true;
  draw();
  await ask(command);
  updating = false;
  draw();
}

async function runDoctor() {
  doctor = "busy";
  draw();
  doctor = (await ask("run_doctor")) || "";
  draw();
}

const VIEWS = {
  ...more.views,

  general: () => [
    h("h1", {}, "General"),
    toggle("Companion", "A small mark by your pointer.", snap.settings.buddy, (buddy) => savePrefs({ buddy })),
    snap.settings.buddy && toggle("Follow my cursor when idle", "Off keeps it in the corner.", snap.settings.followCursor, (followCursor) => savePrefs({ followCursor })),
    snap.settings.buddy && setting("Companion speed", "How fast it moves.",
      choices([["slow", "Slow"], ["", "Normal"], ["fast", "Fast"]], snap.settings.buddySpeed, (buddySpeed) => savePrefs({ buddySpeed }))),
    toggle("Drawing on screen", "Circles, arrows and notes.", snap.settings.drawing, (drawing) => savePrefs({ drawing })),
    snap.settings.drawing && toggle("Let the model see its drawings", "Never when you share only one app.", snap.settings.drawVisible, (drawVisible) => savePrefs({ drawVisible })),
    setting("Working speed", "Careful waits for each step to settle.",
      choices([[false, "Fast"], [true, "Careful"]], snap.settings.careful, (v) => savePrefs({ careful: v === "true" }))),
    autostart(),
    setting("Setup", "Go through the first steps again.", button("Open setup", () => go("setup"))),
  ],

  safety: () => [
    h("h1", {}, "Safety"),
    toggle("Drive mode", "Lets OpenDive use your mouse and keyboard.", snap.settings.driveConsent, (granted) => send({ type: "driveConsent", granted })),
    h("h2", {}, "It asks first"),
    toggle("Ask before risky actions", snap.settings.confirmRisky
      ? "Sends, deletes, buys and publishes wait for you."
      : "It still asks before replacing a file.", snap.settings.confirmRisky, askBeforeRisky),
    stopAsking && h("div", { class: "panel", role: "alertdialog", "aria-label": "Stop asking?" }, h("h2", {}, "Stop asking?"),
      h("p", {}, "OpenDive will send, delete, buy and enter passwords without asking you."),
      h("div", { class: "buttons" },
        h("button", { class: "button main", type: "button", id: "keep-asking", onclick: () => askBeforeRisky(true) }, "Keep asking"),
        button("Turn off", () => { stopAsking = false; savePrefs({ confirmRisky: false }); }, "danger"))),
    snap.settings.confirmRisky && setting("How often it asks", "Fixed rules always apply.",
      choices([["more", "More often"], ["", "Normal"], ["less", "Less often"]], snap.settings.caution, (caution) => savePrefs({ caution }))),
    setting("How long it waits for you", "After this, the answer is no.",
      choices([[15, "15 seconds"], [30, "30 seconds"], [60, "1 minute"], [120, "2 minutes"], [300, "5 minutes"]], String(snap.settings.confirmS), (s) => savePrefs({ confirmS: Number(s) }))),
    h("h2", {}, "What Windows allows"),
    accessRows(),
    h("h2", {}, "Stop it at any time"),
    h("ul", { class: "plain" },
      h("li", {}, "Press Esc twice."),
      h("li", {}, "Choose Stop in the command box or the tray menu."),
      h("li", {}, "In Drive mode, move the mouse or press a key.")),
    setting("Mouse movement that stops it", "In Drive mode. Pick the large one if your hand shakes or your desk gets bumped.",
      choices([["sensitive", "The smallest"], ["", "Normal"], ["steady", "A large one"]], snap.settings.pointer, (pointer) => savePrefs({ pointer }))),
    h("p", { class: "quiet" }, "While a window that runs as administrator is in front, Windows can keep Esc from reaching OpenDive. Click another window first."),
  ],

  shortcuts: () => [
    h("h1", {}, "Shortcuts"),
    notice(snap.shortcutProblem),
    h("div", {}, shortcutRows()),
    ["talkKey", "boxKey"].some((k) => snap.settings[k] !== snap.defaultKeys[k]) &&
      h("div", { class: "buttons" }, button("Use the default shortcuts", () => savePrefs(snap.defaultKeys))),
    h("p", { class: "quiet hint" }, "Click a shortcut, then press the new keys. Esc keeps the old one."),
  ],

  privacy: () => [
    h("h1", {}, "Privacy"),
    sharePanel(),
    !snap.covered && h("p", {}, snap.settings.accepted ? `New since you last agreed: ${list(snap.unaccepted)}. OpenDive waits until you agree.` : "OpenDive waits until you agree."),
    !snap.covered && h("div", { class: "buttons" }, button("Agree", () => act("accept_sharing"), "main"), button("Change the model", () => go("models"))),
    h("p", { class: "quiet" }, "To share one app and nothing else, tick \"Only share\" in the command box."),
    h("h2", {}, "Apps it never sees"),
    h("div", { class: "setting" }, h("label", { for: "excluded" }, "Keep out of"), h("small", {}, "Program names, separated by commas. OpenDive won't see or type in them. Password managers are listed by default."),
      h("div", { class: "under" }, h("input", { class: "field grow", id: "excluded", value: snap.settings.excluded.join(", "), placeholder: "None", autocomplete: "off", spellcheck: "false", onchange: (e) => savePrefs({ excluded: e.target.value.split(",").map((a) => a.trim()).filter(Boolean) }) }))),
    h("h2", {}, "On this PC"),
    toggle("Keep a history", "Requests, steps and cost. Stays on this PC.", snap.settings.keepHistory, (keepHistory) => savePrefs({ keepHistory })),
  ],

  about: () => [
    h("h1", {}, "About"),
    setting("Version", "Open source under the MIT licence.", h("output", { class: "num text" }, snap.version)),
    setting("New versions", updateLine(), snap.update?.version
      ? h("button", { class: "button main", type: "button", disabled: !!updating, onclick: () => runUpdate("install_update") }, updating ? "Downloading" : "Install")
      : h("button", { class: "button", type: "button", disabled: !!updating, onclick: () => runUpdate("check_update") }, updating ? "Looking" : "Look now")),
    toggle("Look once a day", "Asks GitHub for the newest version number. Nothing about you is sent.", snap.settings.checkUpdates, (checkUpdates) => savePrefs({ checkUpdates })),
    setting("Log", "Helps when something goes wrong.", button("Open folder", () => act("open_logs"))),
    setting("Check everything", "Checks keys, screen and speech. No model is asked.", h("button", { class: "button", type: "button", disabled: doctor === "busy", onclick: runDoctor }, doctor === "busy" ? "Checking" : "Check")),
    doctor && doctor !== "busy" && h("div", {},
      h("pre", { class: "report text", tabindex: "0", "aria-label": "What the check found" }, doctor),
      button("Copy", () => navigator.clipboard.writeText(doctor))),
    setting("Custom engine (for developers)", "The address of an OpenDive engine you started on this PC. Leave it empty and OpenDive runs its own.",
      h("input", { class: "field wide", value: snap.settings.brainUrl, placeholder: "ws://127.0.0.1:8765/v1/session", autocomplete: "off", spellcheck: "false", onchange: (e) => savePrefs({ brainUrl: e.target.value.trim() }) })),
    snap.restartNeeded && notice("Quit OpenDive from the tray and start it again to use the brain you chose."),
  ],

  history: () => {
    const body = h("div", {});
    invoke("get_history").then((entries) => body.replaceChildren(...historyList(entries)));
    return [h("h1", {}, "History"), body];
  },
};


const dayOf = (at) => new Date(at).toLocaleDateString("en", { weekday: "long", month: "long", day: "numeric" });
const timeOf = (at) => new Date(at).toLocaleTimeString("en", { hour: "numeric", minute: "2-digit" });
const ENDS = { done: ["check", "Done"], failed: ["fail", "Failed"], stopped: ["stop", "Stopped"] };

function historyList(entries) {
  if (!entries.length) {
    return [h("div", { class: "empty" }, h("p", {},
      snap.settings.keepHistory ? ["Nothing here yet. Press ", caps(snap.settings.boxKey), " and type what you want done."] : "The history is off. You can turn it on under Privacy."))];
  }
  const days = Map.groupBy(entries, (e) => dayOf(e.at));
  return [...[...days].flatMap(([day, list]) => [h("h2", {}, day), h("div", {}, list.map(entryView))]), h("div", { class: "buttons" }, sure("Clear history", "Delete the whole history?", "Delete", () => act("clear_history")))];
}

function entryView(e) {
  const asked = e.state === "done" && asks(e.result);
  const [mark, word] = asked ? ["stop", "Asked you"] : ENDS[e.state] ?? ENDS.stopped;
  const facts = [e.waited >= 1 && `${duration(e.waited)} of it waiting for you`, e.costUsd !== null && `Cost ${money(e.costUsd, false)}`];
  return h("details", {},
    h("summary", {}, h("span", { class: asked ? "stopped" : e.state }, icon(mark), h("span", { class: "sr" }, word)), h("span", { class: "name" }, e.title),
      h("span", { class: "num quiet" }, duration(e.seconds)), h("span", { class: "num quiet" }, timeOf(e.at))),
    h("div", { class: "detail" },
      e.result && h("p", { class: "text" }, e.result),
      h("ol", {}, e.steps.map((s) => h("li", { class: s.ok ? "" : "failed" },
        h("span", {}, s.text, s.detail && `. ${whyFailed(s.detail)}`), h("span", { class: "num" }, s.seconds === null ? "" : duration(s.seconds))))),
      h("p", { class: "quiet" }, facts.filter(Boolean).join(". ")),
      h("div", { class: "buttons" }, button("Copy log", async ({ currentTarget }) => {
        await navigator.clipboard.writeText(logText(e));
        currentTarget.textContent = "Copied";
      }), button("Replay as a preview", ({ currentTarget }) => replay(e, currentTarget)), button("Save as a routine", () => more.newRoutine(e.routine ?? { request: e.title }))),
      h("p", { class: "quiet", role: "status" })));
}

async function replay(e, pressed) {
  const status = pressed.closest(".detail").lastElementChild;
  pressed.disabled = true;
  const went = (await ask("send", { command: { type: "setMode", mode: "dry-run" } })) && (await ask("send", { command: { type: "sendText", text: e.title } }));
  pressed.disabled = false;
  status.textContent = went
    ? "Started. The steps show in the command box, and nothing on your PC changes. OpenDive stays in Preview until you pick another mode there."
    : problem;
  problem = "";
}

const logText = (e) => [
  `${e.title} (${e.state}, ${duration(e.seconds)}, ${new Date(e.at).toISOString()})`,
  ...e.steps.map((s, i) => `${i + 1}. ${s.ok ? "ok" : "failed"}: ${s.text}${s.detail ? ` (${s.detail})` : ""}`),
  e.result ?? "",
].join("\n").trim();


const STEPS = [
  {
    title: "Choose who does the thinking",
    lead: "Pick a model. It looks at your screen and plans the steps.",
    body: () => {
      const p = PROVIDERS.find((x) => x.id === (snap.settings.provider || snap.planner?.split(":")[0])) ?? PROVIDERS[0];
      return [
        h("label", { class: "field-label", for: "provider" }, "Provider"),
        h("select", { class: "field", id: "provider", onchange: (e) => savePrefs({ provider: e.target.value, model: "" }) },
          PROVIDERS.filter((x) => !x.more || x === p).map((x) => h("option", { value: x.id, selected: x === p }, x.name))),
        p.id === "fake" ? h("p", { class: "panel" }, DEMO_LINE) : p.kind === "key" ? keyRow(p) : h("p", { class: "panel" }, snap.planner ? `${p.name} is set up.` : p.more ? missing(p, snap.keys) : `Start ${p.name.split(",")[0]} and download ${p.model} before your first request.`),
        p.kind === "key" && h("p", { class: "quiet" }, "You pay for what you use."),
        p.id !== "fake" && h("div", { class: "buttons" }, button("Just looking? Try the demo", () => savePrefs({ provider: "fake", model: "" }))),
      ];
    },
    ready: () => snap.planner,
    leave: () => snap.settings.provider === $("provider").value || savePrefs({ provider: $("provider").value, model: "" }),
  },
  {
    title: "What leaves your PC",
    lead: "The model has to see your screen to help.",
    body: () => [sharePanel(), h("p", { class: "quiet" }, "Or share one app, each time you ask.")],
    next: "Agree and continue",
    leave: () => act("accept_sharing"),
  },
  {
    title: "How should it work?",
    lead: "You can change it for each request in the command box.",
    body: () => [
      h("div", { role: "radiogroup", "aria-label": "How OpenDive works" }, MODES.map((m) =>
        h("label", { class: "choice" },
          h("input", { type: "radio", name: "mode", id: `m-${m.id}`, disabled: demoBlocks(snap.settings.provider, m.id), checked: m.id === (wantsDrive ? "drive" : snap.settings.mode), onchange: () => pickMode(m.id) }),
          h("b", {}, m.name), h("small", {}, m.line)))),
      snap.settings.provider === "fake" && h("p", { class: "panel" }, DEMO_LINE),
      wantsDrive && h("div", { class: "panel" }, h("h2", {}, DRIVE_CONSENT.title), h("p", {}, DRIVE_CONSENT.line),
        h("div", { class: "buttons" }, button("Not now", () => { wantsDrive = false; draw(); }), button("Allow", allowDrive, "main"))),
    ],
    ready: () => !wantsDrive,
  },
  {
    title: "What Windows allows",
    lead: "OpenDive needs few permissions. Safety lists them later.",
    body: () => [accessRows()],
  },
  {
    title: "Two shortcuts to remember",
    lead: "They work in every app.",
    body: () => [notice(snap.shortcutProblem), h("div", {}, shortcutRows(), autostart())],
    ready: () => !recording,
  },
  {
    title: "Try it",
    lead: "Ask for something small. Press Esc twice to stop everything.",
    body: () => [
      h("ul", { class: "tries" }, ["Open Notepad and write a shopping list", "What is on my screen?", "Show me where to change the wallpaper"].map((t) => h("li", { class: "text" }, t))),
      h("p", { class: "quiet" }, "Next time, press ", caps(snap.settings.boxKey), ", or hold ", caps(snap.settings.talkKey), " and speak."),
    ],
    next: "Open the command box",
    leave: () => act("finish_setup"),
  },
];

function askBeforeRisky(on) {
  stopAsking = !on;
  if (on && !snap.settings.confirmRisky) savePrefs({ confirmRisky: true });
  else draw();
  if (stopAsking) document.getElementById("keep-asking").focus();
}

function pickMode(mode) {
  wantsDrive = mode === "drive" && !snap.settings.driveConsent;
  if (wantsDrive) {
    draw();
    document.querySelector(".panel").scrollIntoView({ block: "nearest" });
  } else send({ type: "setMode", mode });
}

async function allowDrive() {
  wantsDrive = false;
  if (await send({ type: "driveConsent", granted: true })) await send({ type: "setMode", mode: "drive" });
}

function setupView() {
  const now = STEPS[step];
  const move = (by) => { step += by; problem = ""; wantsDrive = false; draw(); $("page").focus(); };
  const next = async () => {
    if (now.leave && !(await now.leave())) return;
    if (now !== STEPS.at(-1)) move(1);
  };
  return [
    h("div", { class: "progress" }, markSvg("idle"), h("i", { "aria-hidden": "true" }, STEPS.map((_, i) => h("b", { class: i <= step ? "past" : "" }))), `Step ${step + 1} of ${STEPS.length}`),
    h("div", {}, h("h1", {}, now.title), h("p", { class: "lead" }, now.lead), notice(problem), now.body()),
    h("footer", {}, step ? button("Back", () => move(-1)) : h("span", {}),
      h("button", { class: "button main", type: "button", disabled: now.ready && !now.ready(), onclick: next }, now.next ?? "Continue")),
  ];
}


function go(to) {
  stopRecording();
  stopAsking = false;
  page = to === "setup" || VIEWS[to] ? to : "general";
  problem = "";
  if (page === "setup") step = 0;
  draw();
  $("page").scrollTop = 0;
}

function draw() {
  const setup = page === "setup";
  const focus = document.activeElement?.id;
  document.body.classList.toggle("setup", setup);
  $("nav").hidden = setup;
  $("nav").replaceChildren(...PAGES.map((p) => (p ? h("button", { type: "button", id: `n-${p[0]}`, "aria-current": p[0] === page && "page", onclick: () => go(p[0]) }, p[1]) : h("hr"))));
  $("page").replaceChildren(...(setup ? setupView() : [notice(problem), VIEWS[page]()]).flat().filter(Boolean));
  if (focus) $(focus)?.focus();
}

on("snapshot", (next) => {
  snap = next;
  if (!recording && !document.activeElement?.matches("input.field, textarea")) draw();
});
on("history", () => page === "history" && draw());
on("page", go);
addEventListener("blur", () => { if (recording) { stopRecording(); draw(); } });
go(location.hash.slice(1));
