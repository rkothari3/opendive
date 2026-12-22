import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { drawsInk, idleSpot, currentStep, duration, canConverse, initial, inkPath, keycaps, money, phase, placePill, plain, reduce, shortcutOf, stoppable } from "../ui/state.js";

const play = (...events) => events.reduce(reduce, initial);
const ready = { type: "connection", state: "ready" };
const sent = { type: "sent", text: "Rename the file" };
const step = (id, state, more) => ({ type: "step", id, text: `Step ${id}`, state, ...more });
const confirm = { type: "confirm", id: "c1", summary: "Send the mail", countdownS: 20, rect: [1, 2, 3, 4] };
const task = (state, result) => ({ type: "task", id: 1, title: "From the brain", state, result });
const usage = (costUsd, sessionCostUsd) => ({ type: "usage", taskId: 1, costUsd, sessionCostUsd });

test("every phase is reached from events alone", () => {
  assert.equal(phase(play(ready)), "idle");
  assert.equal(phase(play(ready, { type: "talk", on: true })), "listening");
  assert.equal(phase(play(ready, { type: "live", on: true })), "listening");
  assert.equal(phase(play(ready, sent)), "thinking");
  assert.equal(phase(play(ready, sent, step("1", "started"))), "acting");
  assert.equal(phase(play(ready, sent, step("1", "started"), step("1", "done"))), "thinking");
  assert.equal(phase(play(ready, sent, confirm)), "confirm");
  assert.equal(phase(play(ready, sent, task("done", "Ok"))), "done");
  assert.equal(phase(play(ready, sent, task("done", "The file is open in another app. What should I do?"))), "asking");
  assert.equal(phase(play(ready, sent, { type: "stopped", reason: "user" })), "stopped");
  assert.equal(phase(play(ready, sent, { type: "error", code: "timeout", message: "Too slow" })), "error");
});

test("a step updates in place and keeps its rect", () => {
  const s = play(sent, step("1", "started", { rect: [1, 2, 3, 4] }), step("2", "started"), step("1", "done", { seconds: 0.4 }));
  assert.deepEqual(s.steps.map((x) => [x.id, x.state]), [["1", "done"], ["2", "started"]]);
  assert.deepEqual(s.steps[0].rect, [1, 2, 3, 4]);
  assert.equal(s.steps[0].seconds, 0.4);
  assert.equal(currentStep(s).id, "2");
});

test("a new request clears the last one, a correction does not", () => {
  const first = play(sent, step("1", "done"), task("done", "Renamed"));
  const second = reduce(first, { type: "sent", text: "Now print it" });
  assert.deepEqual([second.title, second.steps, second.answer], ["Now print it", [], ""]);
  const corrected = play(sent, step("1", "done"), { type: "sent", text: "no, the other one" });
  assert.deepEqual([corrected.title, corrected.steps.length], ["Rename the file", 1]);
});

test("a confirmation closes only by its own id, and with the task", () => {
  const asking = play(sent, confirm);
  assert.equal(reduce(asking, { type: "confirmClosed", id: "old" }).confirm.id, "c1");
  assert.equal(reduce(asking, { type: "confirmClosed", id: "c1" }).confirm, null);
  assert.equal(reduce(asking, { type: "stopped", reason: "user" }).confirm, null);
  assert.equal(reduce(asking, { type: "takeover", by: "mouse" }).confirm, null);
});

test("a voice task starts without a typed request", () => {
  const s = play({ type: "live", on: true }, { type: "transcript", who: "you", text: "open mail", final: true }, task("running"));
  assert.equal(phase(s), "thinking");
  assert.equal(s.title, "From the brain");
});

test("takeover says who stopped it, even when stopped follows", () => {
  const s = play(sent, { type: "takeover", by: "mouse" }, { type: "stopped", reason: "user input" });
  assert.equal(s.stoppedBy, "mouse");
  assert.equal(phase(s), "stopped");
});

test("speech can always be stopped, also after the task is done", () => {
  const s = play(sent, task("done", "Ok"), { type: "speaking", on: true });
  assert.deepEqual([phase(s), stoppable(s)], ["speaking", true]);
  const quiet = reduce(s, { type: "stopped", reason: "user" });
  assert.deepEqual([phase(quiet), stoppable(quiet)], ["stopped", false]);
  assert.equal(stoppable(play(sent, task("done", "Ok"))), false);
});

test("stop during a live conversation ends the conversation", () => {
  const s = play({ type: "live", on: true }, sent, { type: "stopped", reason: "user" });
  assert.equal(s.live, false);
  assert.equal(phase(s), "stopped");
});

test("losing the brain ends the task; a late event does not revive it", () => {
  const s = play(ready, sent, { type: "connection", state: "lost", detail: "It keeps stopping." });
  assert.deepEqual([s.busy, s.connection, phase(s)], [false, "lost", "error"]);
  assert.equal(phase(play(sent, task("done", "Ok"), { type: "label", text: "Listening" })), "done");
});

test("a restarting brain ends the task and its question", () => {
  const restarting = { type: "connection", state: "connecting" };
  const s = play(ready, sent, restarting, ready);
  assert.deepEqual([s.busy, phase(s)], [false, "error"]);
  assert.equal(play(ready, { type: "live", on: true }, confirm, restarting).confirm, null);
});

test("a refusal shows its reason and leaves nothing running", () => {
  const s = play({ type: "talk", on: true }, { type: "refused", code: "sharing", message: "Check first" });
  assert.deepEqual([s.error.code, s.busy, s.talking], ["sharing", false, false]);
});

test("cost keeps the last known total and marks unknown prices", () => {
  assert.equal(money(play().cost, false), "");
  const s = play(usage(0.002, 0.002), usage(null, null));
  assert.equal(money(s.cost, s.unpriced), "$0.0020+");
  assert.equal(money(null, true), "Price unknown");
  assert.equal(money(0.1449, false), "$0.14");
  assert.equal(money(0.00002, false), "under $0.0001");
  assert.equal(money(0, false), "$0");
});

test("ink adds up, is replaced and erased by id, and outlives the task", () => {
  const circle = (id) => ({ type: "ink", op: "circle", id, points: [[1, 2], [3, 4]] });
  assert.equal(play(sent, circle("a"), circle("b"), circle("a")).ink.length, 2);
  assert.deepEqual(play(sent, circle("a"), circle("b"), { type: "ink", op: "erase", id: "a", points: [] }).ink.map((d) => d.id), ["b"]);
  assert.equal(play(sent, circle("a"), task("done", "Ok")).ink.length, 1);
  assert.equal(play(sent, circle("a"), { type: "connection", state: "lost" }).ink.length, 0);
  assert.equal(plain("# Steps\n- **Open** `File`"), "Steps\n• Open File");
});

test("drawings become paths, text alone does not", () => {
  assert.equal(inkPath("box", [[0, 0], [10, 20]]), "M0 0L10 0L10 20L0 20Z");
  assert.match(inkPath("circle", [[0, 0], [10, 10]]), /^M0 5A5 5 0 1 1 10 5A5 5/);
  assert.equal(inkPath("pen", [[0, 0], [1, 1], [2, 0]]), "M0 0L1 1L2 0");
  assert.match(inkPath("arrow", [[0, 0], [100, 0]]), /^M0 0L100 0M87\.7 -6\.7L100 0L87\.7 6\.7$/);
  assert.equal(inkPath("label", [[5, 5]]), "");
});

test("reduce never changes the state it was given", () => {
  const frozen = Object.freeze({ ...initial, steps: Object.freeze([]), ink: Object.freeze([]) });
  for (const e of [sent, step("1", "started"), confirm, task("done"), usage(1, 1), { type: "unknown" }]) reduce(frozen, e);
});

test("durations read naturally", () => {
  assert.deepEqual([0.84, 9.96, 59.4, 125].map(duration), ["0.8 s", "10 s", "59 s", "2 min 5 s"]);
});

test("the pill stays on screen and off its target", () => {
  const screen = { w: 1000, h: 700 };
  const size = { w: 200, h: 28 };
  assert.deepEqual(placePill({ x: 100, y: 100, w: 150, h: 30 }, screen, size), { x: 258, y: 101 });
  assert.deepEqual(placePill({ x: 850, y: 100, w: 140, h: 30 }, screen, size), { x: 792, y: 64 });
  const full = placePill({ x: 0, y: 0, w: 1000, h: 700 }, screen, size);
  assert.ok(full.x >= 8 && full.x + size.w <= 992 && full.y >= 8 && full.y + size.h <= 692);
});

test("a recorded shortcut reads like the one Rust parses", () => {
  const key = (key, code, ...mods) => ({ key, code, ctrlKey: mods.includes("c"), altKey: mods.includes("a"), shiftKey: mods.includes("s"), metaKey: false });
  assert.deepEqual(shortcutOf(key("Control", "ControlLeft", "c")), { text: "Ctrl", done: false });
  assert.deepEqual(shortcutOf(key(" ", "Space", "c", "a")), { text: "Ctrl+Alt+Space", done: true });
  assert.deepEqual(shortcutOf(key("K", "KeyK", "c", "s")), { text: "Ctrl+Shift+K", done: true });
  assert.deepEqual(keycaps("Ctrl+Super+1"), ["Ctrl", "Win", "1"]);
});

test("the app ships the shared design files unchanged", () => {
  const read = (path) => readFileSync(new URL(path, import.meta.url));
  for (const file of ["tokens.css", "fonts.css", "fonts/hanken-grotesk.woff2", "fonts/literata.woff2", "fonts/spline-sans-mono.woff2"]) {
    assert.ok(read(`../ui/${file}`).equals(read(`../../../design/${file}`)), `copy design/${file} to clients/app/ui/${file}`);
  }
});

test("a conversation needs a Gemini or OpenAI key, and forgets the echo state when it ends", () => {
  assert.equal(canConverse({ GEMINI_API_KEY: "missing", ANTHROPIC_API_KEY: "saved" }), false);
  assert.equal(canConverse({ GEMINI_API_KEY: "missing", OPENAI_API_KEY: "environment" }), true);
  assert.equal(canConverse({ GEMINI_API_KEY: "saved", OPENAI_API_KEY: "missing" }), true);
  const on = play({ type: "live", on: true }, { type: "talkOver", on: false });
  assert.equal(on.talkOver, false);
  assert.equal(reduce(on, { type: "live", on: false }).talkOver, null);
});

test("a task for later waits without looking busy, and leaving the list ends nothing", () => {
  const at = (id, state) => ({ type: "task", id, title: `T${id}`, state });
  const idle = play(ready, at(2, "queued"));
  assert.equal(idle.busy, false);
  assert.deepEqual(idle.waiting, [{ id: 2, title: "T2" }]);
  const working = reduce(idle, at(1, "active"));
  const removed = reduce(working, at(2, "done"));
  assert.deepEqual([removed.busy, removed.title, removed.waiting], [true, "T1", []]);
  assert.equal(reduce(removed, at(1, "done")).ended, "done");
  const started = reduce(idle, at(2, "active"));
  assert.deepEqual([started.busy, started.title, started.waiting], [true, "T2", []]);
  assert.deepEqual(reduce(idle, { type: "connection", state: "lost" }).waiting, []);
});

test("the ink is drawn by one window: the one screenshots include, when there is one", () => {
  const who = (prefs) => ["overlay-0", "ink-0"].filter((label) => drawsInk(label, prefs));
  assert.deepEqual(who({ drawing: true, drawVisible: false }), ["overlay-0", "ink-0"]);
  assert.deepEqual(who({ drawing: true, drawVisible: true }), ["ink-0"]);
  assert.deepEqual(who({ drawing: false, drawVisible: true }), []);
});

test("a companion told not to follow waits in the corner of the pointer's screen", () => {
  const screen = { w: 1000, h: 800 };
  const at = (cursor, follow) => placePill(idleSpot(cursor, follow, screen), screen, { w: 30, h: 30 });
  assert.deepEqual(at([100, 100], false), at([600, 300], false));
  assert.ok(at([100, 100], false).x > 900 && at([100, 100], false).y > 600);
  assert.notDeepEqual(at([100, 100], true), at([600, 300], true));
});

test("a confirmation nobody answered ends as a calm stop with its own words, not an error", () => {
  const note = "Stopped: you didn't confirm \u201cTurn on dark mode\u201d.";
  const s = play(ready, sent, confirm, { type: "error", code: "not_confirmed", message: note });
  assert.equal(phase(s), "stopped");
  assert.equal(s.error, null);
  assert.equal(s.stopNote, note);
  assert.equal(reduce(s, { type: "sent", text: "Again" }).stopNote, "");
});
