import { $, drawMark, h, icon, invoke, on } from "./dom.js";
import { DRIVE_CONSENT, FIXES, MODES, PHASES, STOPPED_BY, demoBlocks, whyFailed } from "./copy.js";
import { canConverse, currentStep, duration, initial, money, phase, reduce, stoppable } from "./state.js";

let state = initial;
let snap = null;
let began = 0;
let stepsOpen = false;
let answerOpen = false;
let shownAnswer = "";
let asking = false;
let installing = false;
let installProblem = "";

const send = (command) =>
  invoke("send", { command }).catch((why) => dispatch({ type: "refused", code: why.code ?? "app", message: why.message ?? String(why) }));
const openPage = (page) => invoke("open_page", { page });

function dispatch(event) {
  const before = state;
  state = reduce(state, event);
  if (state.busy && !before.busy) began = performance.now();
  render(before);
}


function statusText(now) {
  if (state.connection === "lost" && now !== "confirm") return "Not running";
  if (state.connection === "connecting" && now === "idle") return snap?.planner || snap?.demo ? "Starting" : "Set up a model to begin";
  if (now === "listening" && state.heard) return state.heard;
  if (now === "speaking" && state.live && state.talkOver !== null) return state.talkOver ? "Speaking. Talk to cut in" : "Speaking. Wait for it to finish, then talk";
  return PHASES[now];
}

function render(before) {
  const now = phase(state);
  const off = state.connection === "lost" || (state.connection === "connecting" && now === "idle");
  drawMark($("mark"), off ? "off" : now);
  $("status").textContent = statusText(now);
  $("cost").textContent = money(state.cost, state.unpriced);
  $("request").placeholder = state.busy ? "Add a correction" : "What should OpenDive do?";
  $("live").hidden = !state.live && !(snap?.settings.live && (snap.demo || canConverse(snap.keys)));
  $("live").setAttribute("aria-pressed", state.live);
  $("live").title = state.live ? "End the conversation" : "Start a conversation";
  $("live").setAttribute("aria-label", $("live").title);
  // The mode picker takes the header's place only when idle and ready; any other state shows its status word.
  const idleReady = !state.busy && now === "idle" && state.connection === "ready";
  $("status").hidden = idleReady;
  $("modes").hidden = !idleReady;
  $("work").hidden = !stoppable(state) && !state.steps.length && !state.title;
  $("title").textContent = state.title || (state.speaking ? "Speaking" : "Your request");
  $("stop").hidden = !stoppable(state);
  $("timer").hidden = !state.busy;
  if (!before || state.steps !== before.steps || state.busy !== before.busy || state.ended !== before.ended) renderSteps();
  if (!before || ["answer", "error", "ended", "stoppedBy", "stopNote", "busy", "connection", "detail"].some((k) => state[k] !== before[k])) renderOutcome();
  if (!before || state.app !== before.app || state.busy !== before.busy) renderScope();
  if (!before || state.waiting !== before.waiting || state.busy !== before.busy) renderWaiting();
  invoke("set_activity", { activity: now === "asking" ? "done" : now });
}

function renderSteps() {
  const { steps } = state;
  const current = currentStep(state);
  // A failed step the run got past is history: it shows in the full list, not on its own.
  const ended = state.ended === "failed";
  const live = state.busy || ended && steps.some((s) => s.state === "failed");
  const shown = stepsOpen ? steps : steps.filter((s) => s === current || ended && s.state === "failed");
  const marks = { started: () => h("span", { class: "now" }), done: () => icon("check"), failed: () => icon("fail") };
  const words = { started: "now: ", done: "done: ", failed: "failed: " };
  const list = $("steps");
  list.replaceChildren(...shown.map((s) =>
    h("li", { "data-state": s.state }, marks[s.state](),
      h("span", {}, h("span", { class: "sr" }, words[s.state]), s.text),
      s.detail && h("small", {}, whyFailed(s.detail)))));
  list.scrollTop = list.scrollHeight;
  list.classList.toggle("more", list.scrollHeight > list.clientHeight);
  list.hidden = !live;
  const toggle = $("steps-toggle");
  // Only offer the disclosure when it hides something (or is open, so it can close).
  toggle.hidden = !live || (!stepsOpen && shown.length === steps.length);
  toggle.setAttribute("aria-expanded", String(stepsOpen));
  toggle.replaceChildren(`Step ${steps.indexOf(current) + 1} of ${steps.length}`, icon("chevron"));
}

function renderWaiting() {
  const act = (id, action) => () => send({ type: "taskAction", taskId: id, action });
  const had = $("waiting").contains(document.activeElement);
  $("waiting").hidden = !state.waiting.length;
  $("waiting-list").replaceChildren(...state.waiting.map((t) =>
    h("li", {}, h("span", { class: "text" }, t.title),
      h("button", { class: "button", disabled: state.busy, "aria-label": `Start: ${t.title}`, onclick: act(t.id, "activate") }, "Start"),
      h("button", { class: "button", "aria-label": `Remove: ${t.title}`, onclick: act(t.id, "dismiss") }, "Remove"))));
  if (had) ($("waiting-list").querySelector("button:not(:disabled)") ?? $("request")).focus();
}

function renderOutcome() {
  const box = $("outcome");
  const out = outcome();
  box.hidden = !out;
  if (out) box.replaceChildren(...out);
}

function outcome() {
  if (snap && !snap.planner && !snap.demo && !state.error) {
    return [
      h("p", {}, "OpenDive needs a model: your own API key, or one that runs on this PC."),
      h("div", { class: "buttons" }, h("button", { class: "button main", onclick: () => openPage(snap.settings.onboarded ? "models" : "setup") }, "Choose a model")),
    ];
  }
  if (state.error || state.connection === "lost" || state.ended === "failed") {
    const fix = FIXES[state.error?.code];
    const lost = state.connection === "lost";
    const why = state.error?.message || (lost && (state.detail || "OpenDive stopped unexpectedly. Try again.")) || state.answer || "The request did not finish.";
    return [
      h("div", { class: "problem", role: "alert" }, icon("alert"), h("p", { class: "text" }, why)),
      (fix || lost) && h("div", { class: "buttons" },
        fix && h("button", { class: "button", onclick: () => openPage(fix.page) }, fix.label),
        lost && h("button", { class: "button", onclick: () => invoke("restart_brain") }, "Start it again"),
        lost && h("button", { class: "button", onclick: () => invoke("open_logs") }, "Open the log")),
    ].filter(Boolean);
  }
  if (state.ended === "stopped") return [h("p", { class: "quiet" }, state.stopNote || STOPPED_BY[state.stoppedBy] || STOPPED_BY.you)];
  if (!state.answer) return null;
  if (state.answer !== shownAnswer) {
    shownAnswer = state.answer;
    answerOpen = false;
  }
  const long = state.answer.length > 70 || state.answer.includes("\n");
  const more = long && h("button", { class: "button ghost", "aria-expanded": String(answerOpen), onclick: () => { answerOpen = !answerOpen; renderOutcome(); } }, answerOpen ? "Less" : "More");
  const dismiss = !state.busy && h("button", { class: "button ghost", "aria-label": "Dismiss answer", title: "Dismiss", onclick: () => dispatch({ type: "clear" }) }, icon("close"));
  if (!answerOpen) {
    return [h("div", { class: "row said-row" }, h("p", { class: "said one text", tabindex: "0" }, state.answer), more, dismiss)];
  }
  return [
    h("p", { class: "said text", tabindex: "0" }, state.answer),
    h("div", { class: "buttons" },
      !state.busy && h("button", { class: "button", onclick: copyAnswer }, icon("copy"), "Copy"),
      !state.busy && h("button", { class: "button", title: "Type this answer into the app you were using", onclick: () => send({ type: "insertAnswer", text: state.answer }) },
        icon("insert"), "Insert"),
      more, dismiss),
  ].filter(Boolean);
}

async function copyAnswer({ currentTarget: button }) {
  await navigator.clipboard.writeText(state.answer);
  button.lastChild.textContent = "Copied";
  setTimeout(() => { button.lastChild.textContent = "Copy"; }, 1500);
}


function renderUpdate() {
  const version = snap?.update?.later ? null : snap?.update?.version;
  $("update").hidden = !version;
  if (!version) return;
  $("update").replaceChildren(
    h("p", { class: "grow", role: "status" }, installProblem || `OpenDive ${version} is ready.`),
    h("button", { class: "button ghost", disabled: installing, onclick: () => invoke("update_later") }, "Later"),
    h("button", { class: "button", disabled: installing, title: "Downloads it, checks the signature and closes OpenDive to install", onclick: install }, installing ? "Downloading" : "Update"));
}

async function install() {
  installing = true;
  installProblem = "";
  renderUpdate();
  await invoke("install_update").catch((why) => { installProblem = why.message ?? String(why); });
  installing = false;
  renderUpdate();
}


function renderModes() {
  const mode = snap.settings.mode;
  $("modes").replaceChildren(...MODES.flatMap((m) => [
    h("label", {}, h("input", { type: "radio", name: "mode", value: m.id, disabled: demoBlocks(snap.settings.provider, m.id), checked: m.id === (asking ? "drive" : mode), onchange: () => pickMode(m.id), "aria-describedby": `mode-${m.id}` }), m.name),
    h("span", { class: "sr", id: `mode-${m.id}` }, m.line),
  ]));
  $("consent").hidden = !asking;
  if (asking) {
    $("consent").replaceChildren(h("div", { class: "ask-first" },
      h("h3", {}, DRIVE_CONSENT.title), h("p", {}, DRIVE_CONSENT.line),
      h("div", { class: "buttons" },
        h("button", { class: "button", onclick: () => { asking = false; renderModes(); } }, "Not now"),
        h("button", { class: "button main", onclick: allowDrive }, "Allow"))));
  }
}

function pickMode(mode) {
  asking = mode === "drive" && !snap.settings.driveConsent;
  if (asking) renderModes();
  else send({ type: "setMode", mode }).then(refocus);
}

async function allowDrive() {
  asking = false;
  await send({ type: "driveConsent", granted: true });
  await send({ type: "setMode", mode: "drive" });
  refocus();
}

const refocus = () => $("modes").querySelector(":checked")?.focus();

function renderScope() {
  if (!state.busy && $("only").checked) send({ type: "setScope", app: null }); // the row hides when a task ends, so clear its scope too
  $("scope").hidden = !(state.app && state.busy);
  $("only").checked = false;
}


for (const [id, name] of [["open-history", "history"], ["open-settings", "settings"], ["hide", "close"], ["go", "send"], ["live", "mic"]]) {
  $(id).replaceChildren(icon(name));
}
$("stop").append(icon("stop"), "Stop");
$("stop").onclick = () => send({ type: "stop" });
$("steps-toggle").onclick = () => {
  stepsOpen = !stepsOpen;
  renderSteps();
};
$("hide").onclick = () => invoke("hide_bar");
$("open-history").onclick = () => openPage("history");
$("open-settings").onclick = () => openPage("general");
$("live").onclick = () => send(state.live ? { type: "liveStop" } : { type: "liveStart", speak: snap.settings.speak });
$("only").onchange = (e) => send({ type: "setScope", app: e.target.checked ? state.app : null });
$("ask").onsubmit = (e) => {
  e.preventDefault();
  const text = $("request").value.trim();
  if (!text) return;
  $("request").value = "";
  dispatch({ type: "sent", text });
  send({ type: "sendText", text });
};
document.addEventListener("keydown", (e) => {
  if (e.key !== "Escape") return;
  if (asking) { asking = false; renderModes(); }
  else if (stoppable(state)) send({ type: "stop" });
  else invoke("hide_bar");
});

setInterval(() => {
  if (state.busy) $("timer").textContent = duration((performance.now() - began) / 1000);
}, 100);

on("opendive", dispatch);
on("shell", (e) => {
  if (e.type === "focus") { $("request").focus(); $("request").select(); return; }
  if (e.type === "opened" && !state.busy) {
    dispatch({ type: "clear" });
    if ($("only").checked) send({ type: "setScope", app: null });
  }
  dispatch(e);
});
on("snapshot", (next) => { snap = next; renderModes(); render(null); renderScope(); renderUpdate(); });

snap = await invoke("get_snapshot");
renderModes();
render(null);
renderScope();
renderUpdate();
new ResizeObserver(([entry]) => invoke("fit_bar", { height: Math.ceil(entry.borderBoxSize[0].blockSize) })).observe($("bar"));
