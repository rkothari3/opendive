import { $, drawMark, h, invoke, label, on, svg } from "./dom.js";
import { PHASES } from "./copy.js";
import { currentStep, drawsInk, idleSpot, initial, inkPath, phase, placePill, plain, reduce, stoppable } from "./state.js";

let state = initial;
let cursor = null;
let prefs = (await invoke("get_snapshot")).settings;

const show = (el, on) => el.classList.toggle("gone", !on);

function words(now) {
  if (now === "idle") return "";
  if (now === "listening" && state.heard) return state.heard;
  if (now === "acting") return currentStep(state).text;
  return PHASES[now];
}

function render() {
  if (label.startsWith("ink-")) return;
  const now = phase(state);
  const rect = now === "confirm" ? state.confirm.rect : now === "acting" ? currentStep(state).rect : null;
  show($("target"), rect);
  $("target").classList.toggle("waiting", now === "confirm");
  if (rect) {
    Object.assign($("target").style, { left: `${rect.x - 4}px`, top: `${rect.y - 4}px`, width: `${rect.w + 8}px`, height: `${rect.h + 8}px` });
  }
  drawMark($("mark"), now);
  $("says").textContent = words(now);
  $("pill").hidden = now === "idle";
  $("hint").hidden = !stoppable(state);
  show($("buddy"), state.speaking || (now !== "confirm" && (rect || (prefs.buddy && cursor))));
  place(rect);
}

function place(rect) {
  const buddy = $("buddy");
  buddy.classList.toggle("glide", !!rect);
  buddy.dataset.speed = prefs.buddySpeed;
  const size = { w: buddy.offsetWidth, h: buddy.offsetHeight };
  const beside = rect ?? idleSpot(cursor, prefs.followCursor, { w: innerWidth, h: innerHeight });
  const at = placePill(beside, { w: innerWidth, h: innerHeight }, size, rect ? 12 : 8);
  buddy.style.transform = `translate(${at.x}px, ${at.y}px)`;
}

function renderInk() {
  const drawings = drawsInk(label, prefs) ? state.ink : [];
  const lines = [];
  const notes = [];
  for (const d of drawings) {
    const path = inkPath(d.op, d.points);
    const color = /^(#[0-9a-f]{6}([0-9a-f]{2})?|[a-z]+)$/i.test(d.color ?? "") ? d.color : null;
    for (const cls of !path ? [] : d.op === "marker" ? ["marker"] : ["halo", "line"]) {
      const el = svg("path", { d: path, class: cls });
      if (color) el.style.setProperty("--ink-color", color);
      if (d.width) el.style.strokeWidth = cls === "halo" ? d.width + 3 : d.width;
      el.dataset.id = d.id;
      lines.push(el);
    }
    if (!d.text && !d.step) continue;
    const note = h("div", { class: d.op === "answer" ? "answer" : "" }, d.step && h("b", {}, String(d.step)), plain(d.text));
    note.dataset.id = d.id;
    notes.push([note, d.points]);
  }
  $("ink").replaceChildren(...lines);
  $("notes").replaceChildren(...notes.map(([n]) => n));
  for (const [note, points] of notes) {
    const xs = points.map((p) => p[0]);
    const ys = points.map((p) => p[1]);
    const box = { x: Math.min(...xs), y: Math.min(...ys), w: Math.max(...xs) - Math.min(...xs), h: Math.max(...ys) - Math.min(...ys) };
    const at = placePill(box, { w: innerWidth, h: innerHeight }, { w: note.offsetWidth, h: note.offsetHeight });
    Object.assign(note.style, { left: `${at.x}px`, top: `${at.y}px` });
  }
}

on("overlay", (event) => {
  if (event.type === "ink" && event.op === "erase") {
    for (const el of document.querySelectorAll("#ink *, #notes div")) if (el.dataset.id === event.id) el.classList.add("leaving");
    const drawing = state.ink.find((d) => d.id === event.id);
    setTimeout(() => {
      if (state.ink.includes(drawing)) { state = reduce(state, event); renderInk(); }
    }, 200);
    return;
  }
  const ink = state.ink;
  state = reduce(state, event);
  render();
  if (state.ink !== ink) renderInk();
});
on("shell", (event) => { state = reduce(state, event.type === "opened" && !state.busy ? { type: "clear" } : event); render(); });
on("cursor", (at) => { cursor = at; render(); });
on("snapshot", (snap) => { prefs = snap.settings; render(); renderInk(); });
render();
