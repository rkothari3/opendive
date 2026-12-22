
export const initial = {
  connection: "connecting",
  detail: null,
  busy: false,
  title: "",
  ended: null,
  steps: [],
  confirm: null,
  answer: "",
  error: null,
  talking: false,
  speaking: false,
  talkOver: null,
  live: false,
  heard: "",
  stoppedBy: "",
  ink: [],
  app: null,
  cost: null,
  unpriced: false,
  task: null,
  waiting: [],
};

const fresh = (s, title) => ({
  ...s, title, busy: true, ended: null, steps: [], confirm: null, answer: "", error: null, stoppedBy: "", stopNote: "", task: null,
});

const finish = (s, ended, more) => ({ ...s, busy: false, confirm: null, ended, ...more });

const OVER = { done: "done", stopped: "stopped", failed: "failed" };

export function reduce(s, e) {
  switch (e.type) {
    case "connection": {
      const next = { ...s, connection: e.state, detail: e.detail ?? null };
      if (e.state === "ready") return next;
      Object.assign(next, { ink: [], waiting: [], confirm: null });
      return s.busy ? finish(next, "failed") : next;
    }
    case "sent":
      return s.busy ? s : fresh(s, e.text);
    case "label":
      if (e.text === "Thinking" && !s.busy) return fresh(s, s.heard);
      if (e.text === "Paused" && s.busy) return finish(s, "stopped");
      return s;
    case "say":
      return { ...s, answer: e.text };
    case "step": {
      const step = { id: e.id, text: e.text, state: e.state, detail: e.detail ?? null, seconds: e.seconds ?? null, rect: e.rect ?? null };
      const at = s.steps.findIndex((x) => x.id === e.id);
      const steps = at < 0 ? [...s.steps, step] : s.steps.with(at, { ...step, rect: step.rect ?? s.steps[at].rect });
      return { ...s, steps };
    }
    case "confirm":
      return { ...s, confirm: { id: e.id, summary: e.summary, seconds: e.countdownS, rect: e.rect ?? null } };
    case "confirmClosed":
      return s.confirm?.id === e.id ? { ...s, confirm: null } : s;
    case "task": {
      const ended = OVER[e.state];
      const atWork = s.busy && s.task === e.id;
      const others = s.waiting.filter((t) => t.id !== e.id);
      if (e.state === "queued") return atWork ? s : { ...s, waiting: [...others, { id: e.id, title: e.title }] };
      const next = { ...s, waiting: others };
      if (!ended) return s.busy ? { ...next, title: s.title || e.title, task: e.id } : { ...fresh(next, e.title), task: e.id };
      if (others.length < s.waiting.length || (s.task !== null && !atWork && s.busy)) return next;
      return finish(next, ended, { title: s.title || e.title, answer: e.result || s.answer });
    }
    case "live":
      return { ...s, live: e.on, heard: "", talkOver: e.on ? s.talkOver : null };
    case "talk":
      return { ...s, talking: e.on, heard: e.on ? "" : s.heard };
    case "speaking":
      return { ...s, speaking: e.on };
    case "talkOver":
      return { ...s, talkOver: e.on };
    case "transcript":
      return e.who === "you" ? { ...s, heard: e.text } : { ...s, answer: e.text };
    case "ink": {
      const others = s.ink.filter((d) => d.id !== e.id);
      if (e.op === "erase") return { ...s, ink: others };
      return { ...s, ink: [...others, { id: e.id, op: e.op, points: e.points, text: e.text ?? "", color: e.color ?? null, width: e.width ?? null, step: e.step ?? null }] };
    }
    case "usage":
      return { ...s, cost: e.sessionCostUsd ?? s.cost, unpriced: s.unpriced || e.costUsd === null };
    case "takeover":
      return finish(s, "stopped", { stoppedBy: e.by });
    case "stopped":
      return finish(s, "stopped", { live: false, talkOver: null, talking: false, speaking: false, stoppedBy: s.stoppedBy || "you" });
    case "error":
      if (e.code === "not_confirmed") return finish(s, "stopped", { stoppedBy: "you", stopNote: e.message });
      return finish(s, "failed", { error: { code: e.code, message: e.message } });
    case "refused":
      return finish(s, null, { talking: false, error: { code: e.code, message: e.message } });
    case "opened":
      return { ...s, app: e.app ?? null };
    case "clear":
      return { ...s, title: "", ended: null, steps: [], answer: "", error: null, stoppedBy: "", stopNote: "", heard: "" };
    default:
      return s;
  }
}

export const stoppable = (s) => s.busy || s.speaking;

// A run that ends on a question is waiting for an answer, not done.
export const asks = (text) => /\?["'”’)]*\s*$/.test(text ?? "");

export function phase(s) {
  if (s.confirm) return "confirm";
  if (s.busy) return s.steps.some((x) => x.state === "started") ? "acting" : "thinking";
  if (s.talking) return "listening";
  if (s.speaking) return "speaking";
  if (s.error || s.ended === "failed") return "error";
  if (s.live) return "listening";
  if (s.ended === "done" && asks(s.answer)) return "asking";
  if (s.ended) return s.ended;
  return "idle";
}

export const currentStep = (s) => s.steps.findLast((x) => x.state === "started") ?? s.steps.at(-1) ?? null;

export const canConverse = (keys) => ["GEMINI_API_KEY", "OPENAI_API_KEY"].some((k) => (keys?.[k] ?? "missing") !== "missing");

export function money(cost, unpriced) {
  if (cost === null) return unpriced ? "Price unknown" : "";
  const text = cost === 0 ? "$0" : cost < 0.0001 ? "under $0.0001" : cost < 0.1 ? `$${cost.toFixed(4)}` : `$${cost.toFixed(2)}`;
  return unpriced ? `${text}+` : text;
}

export function duration(seconds) {
  if (seconds < 9.95) return `${seconds.toFixed(1)} s`;
  const whole = Math.round(seconds);
  return whole < 60 ? `${whole} s` : `${Math.floor(whole / 60)} min ${whole % 60} s`;
}

export function placePill(target, screen, size, gap = 8) {
  const clamp = (v, max) => Math.min(Math.max(v, gap), Math.max(max - gap, gap));
  const x = clamp(target.x, screen.w - size.w);
  const y = clamp(target.y + (target.h - size.h) / 2, screen.h - size.h);
  const spots = [
    { x: target.x + target.w + gap, y },
    { x, y: target.y - size.h - gap },
    { x, y: target.y + target.h + gap },
    { x: target.x - size.w - gap, y },
  ];
  const fits = (p) => p.x >= gap && p.y >= gap && p.x + size.w <= screen.w - gap && p.y + size.h <= screen.h - gap;
  return spots.find(fits) ?? { x: clamp(spots[0].x, screen.w - size.w), y };
}

const MODIFIERS = ["Control", "Alt", "Shift", "Meta", "AltGraph"];

export function shortcutOf(e) {
  const parts = [e.ctrlKey && "Ctrl", e.altKey && "Alt", e.shiftKey && "Shift", e.metaKey && "Super"].filter(Boolean);
  if (MODIFIERS.includes(e.key)) return { text: parts.join("+"), done: false };
  return { text: [...parts, e.code.replace(/^(Key|Digit)/, "")].join("+"), done: true };
}

export const keycaps = (text) => text.split("+").map((k) => (k === "Super" ? "Win" : k));

export const plain = (text) => text.replace(/^#{1,6} +/gm, "").replace(/^([ \t]*)[*-] +/gm, "$1• ").replace(/\*\*|__|`/g, "");

export function inkPath(op, points) {
  if (points.length < 2 || ["step", "label", "card", "text", "answer"].includes(op)) return "";
  const at = (p) => `${+p[0].toFixed(1)} ${+p[1].toFixed(1)}`;
  const [[x1, y1], [x2, y2]] = points;
  if (op === "box" || op === "rect" || op === "highlight") {
    return `M${at([x1, y1])}L${at([x2, y1])}L${at([x2, y2])}L${at([x1, y2])}Z`;
  }
  if (op === "circle" || op === "ellipse") {
    const radii = at([Math.abs(x2 - x1) / 2, Math.abs(y2 - y1) / 2]);
    const y = (y1 + y2) / 2;
    return `M${at([x1, y])}A${radii} 0 1 1 ${at([x2, y])}A${radii} 0 1 1 ${at([x1, y])}Z`;
  }
  const line = `M${points.map(at).join("L")}`;
  if (op !== "arrow") return line;
  const [[ax, ay], [bx, by]] = points.slice(-2);
  const angle = Math.atan2(by - ay, bx - ax);
  const wing = (turn) => at([bx - 14 * Math.cos(angle + turn), by - 14 * Math.sin(angle + turn)]);
  return `${line}M${wing(0.5)}L${at([bx, by])}L${wing(-0.5)}`;
}

export const drawsInk = (label, prefs) => prefs.drawing && (label.startsWith("ink-") || !prefs.drawVisible);

export function idleSpot(cursor, follow, screen) {
  if (!cursor) return { x: screen.w / 2, y: screen.h, w: 0, h: 0 };
  if (!follow) return { x: screen.w, y: screen.h - 96, w: 0, h: 0 };
  return { x: cursor[0] + 10, y: cursor[1] + 18, w: 0, h: 0 };
}
