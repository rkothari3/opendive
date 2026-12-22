
const { core, event, webviewWindow } = window.__TAURI__;

export const label = webviewWindow.getCurrentWebviewWindow().label;
export const invoke = (name, args) => core.invoke(name, args);
export const on = (name, fn) => event.listen(name, (e) => fn(e.payload), { target: { kind: "WebviewWindow", label } });

export const $ = (id) => document.getElementById(id);

export function h(tag, props = {}, ...children) {
  const el = document.createElement(tag);
  set(el, props);
  el.append(...children.flat().filter((c) => c !== null && c !== undefined && c !== false));
  return el;
}

function set(el, props) {
  for (const [k, v] of Object.entries(props)) {
    if (v === null || v === undefined || v === false) continue;
    if (k.startsWith("on")) el.addEventListener(k.slice(2), v);
    else if (k === "value" || k === "checked") el[k] = v;
    else el.setAttribute(k, v === true ? "" : v);
  }
}

const SVG = "http://www.w3.org/2000/svg";
export function svg(tag, props = {}, ...children) {
  const el = document.createElementNS(SVG, tag);
  set(el, props);
  el.append(...children);
  return el;
}

const PATHS = {
  send: ["M8 13V3", "M3.5 7.5 8 3l4.5 4.5"],
  mic: ["M8 2a2 2 0 0 1 2 2v4a2 2 0 0 1-4 0V4a2 2 0 0 1 2-2Z", "M3.5 8a4.5 4.5 0 0 0 9 0", "M8 12.5V14.5"],
  settings: ["M2 4.5h7", "M13 4.5h1", "M2 11.5h1", "M7 11.5h7", "M11 2.8v3.4", "M5 9.8v3.4"],
  history: ["M2.5 8a5.5 5.5 0 1 0 1.7-4", "M2.5 2.5v3h3", "M8 5v3.2l2 1.3"],
  close: ["m4 4 8 8", "m12 4-8 8"],
  chevron: ["m4 6 4 4 4-4"],
  stop: ["M4 4h8v8H4Z"],
  check: ["m3 8.5 3.2 3.2L13 4.8"],
  fail: ["m4.5 4.5 7 7", "m11.5 4.5-7 7"],
  alert: ["M8 2 14.5 13.5h-13Z", "M8 6.5v3", "M8 11.6v.1"],
  copy: ["M5.5 5.5h8v8h-8Z", "M10.5 5.5v-3h-8v8h3"],
  insert: ["M8 2.5v7", "m5 7 3 3 3-3", "M3 13.5h10"],
  wait: ["M6 4.5v7", "M10 4.5v7"],
  app: ["M2 3.5h12v9H2Z", "M2 6.3h12"],
};

export const icon = (name) =>
  svg("svg", { class: "icon", viewBox: "0 0 16 16", "aria-hidden": "true" }, ...PATHS[name].map((d) => svg("path", { d })));

const dot = (r) => svg("circle", { class: "solid", cx: 12, cy: 12, r });
const ring = (r, cls = "") => svg("circle", { class: cls, cx: 12, cy: 12, r });
const cut = (d) => svg("path", { class: "cut", d });

const buoy = () => [
  svg("path", { d: "M13.23 19.78A7.88 7.88 0 1 1 19.78 13.23" }), dot(2.7),
  svg("path", { class: "solid", d: "M21.15 21.15h-6.15l6.15-6.15z" }),
];

const MARKS = {
  idle: buoy,
  off: buoy,
  listening: () => [dot(3.6), ring(6.8), ring(10.4, "ring")],
  speaking: () => [dot(3.6), svg("path", { d: "M8.2 7.8a6 6 0 0 0 0 8.4m7.6-8.4a6 6 0 0 1 0 8.4M4.9 4.8a10.2 10.2 0 0 0 0 14.4M19.1 4.8a10.2 10.2 0 0 1 0 14.4" })],
  thinking: () => [dot(3.6), svg("path", { class: "turn", d: "M21.4 12A9.4 9.4 0 1 1 12 2.6" })],
  acting: () => [dot(10.4), svg("path", { class: "knock", d: "M8.4 6.6v9.6l2.7-2.4 1.8 3.7 2-1-1.8-3.6h3.7z" })],
  confirm: () => [dot(10.4), cut("M9 8.2v7.6M15 8.2v7.6")],
  done: () => [dot(10.4), cut("m7.4 12.4 3.1 3.1 6.2-6.6")],
  error: () => [ring(9.4), svg("path", { d: "m8.8 8.8 6.4 6.4m0-6.4-6.4 6.4" })],
  stopped: () => [ring(9.4), svg("rect", { class: "solid", x: 8.8, y: 8.8, width: 6.4, height: 6.4, rx: 0.8 })],
};

export function drawMark(el, phase) {
  if (el.dataset.phase === phase) return;
  el.dataset.phase = phase;
  el.replaceChildren(...MARKS[phase === "asking" ? "confirm" : phase]());
}

export const markSvg = (phase) => {
  const el = svg("svg", { class: "mark", viewBox: "0 0 24 24", "aria-hidden": "true" });
  drawMark(el, phase);
  return el;
};
