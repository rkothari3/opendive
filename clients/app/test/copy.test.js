import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { test } from "node:test";
import { whyFailed, CLOUD_VOICES, PROVIDERS, SPEECH, demoBlocks, friendlyApp, missing } from "../ui/copy.js";

const settings = readFileSync(new URL("../src/settings.rs", import.meta.url), "utf8");
const shell = readFileSync(new URL("../src/shell.rs", import.meta.url), "utf8");
const pages = ["main.js", "pages.js"].map((f) => readFileSync(new URL(`../ui/${f}`, import.meta.url), "utf8")).join("\n");

test("the app accepts every provider and speech model the pages offer", () => {
  const vendors = [...settings.matchAll(/vendor\(\s*"([^"]+)"/g)].map((m) => m[1]);
  assert.deepEqual(PROVIDERS.map((p) => p.id).sort(), vendors.sort());
  for (const m of SPEECH) assert.ok(settings.includes(`"${m.id}"`), m.id);
});

test("OpenAI's voices need a key, and are saved as the app reads them", () => {
  const voice = readFileSync(new URL("../src/voice.rs", import.meta.url), "utf8");
  assert.match(voice, /CLOUD: &str = "openai:"/);
  assert.ok(CLOUD_VOICES.every(([id]) => id.startsWith("openai:")));
  assert.match(pages, /const cloud = app\.snap\.keys\.OPENAI_API_KEY !== "missing";/);
  assert.match(pages, /cloud && h\("optgroup", \{ label: "OpenAI" \}/);
});

test("every command a page calls is registered", () => {
  const registered = shell.slice(shell.indexOf("generate_handler!"));
  const called = [...pages.matchAll(/\b(?:ask|act|invoke|keepNotes)\("([a-z_]+)"|keep\("[a-z]+", "([a-z_]+)"/g)].map((m) => m[1] ?? m[2]);
  assert.ok(called.length > 25);
  for (const name of called) assert.match(registered, new RegExp(`\\b${name},`), name);
});

test("the demo leaves only the modes that never act", () => {
  const open = ["dry-run", "background", "drive", "guide"].filter((m) => !demoBlocks("fake", m));
  assert.deepEqual(open, ["dry-run", "guide"]);
  assert.equal(demoBlocks("gemini", "drive"), false);
});

test("a provider that cannot run says what it needs", () => {
  const of = (id) => PROVIDERS.find((p) => p.id === id);
  assert.match(missing(undefined, {}), /Add a key/);
  assert.match(missing(of("chatgpt-plan"), {}), /Accounts/);
  assert.match(missing(of("vllm"), {}), /name of the model/);
  assert.match(missing(of("openai"), { OPENAI_API_KEY: "missing" }), /needs a key/);
  assert.equal(missing(of("openai"), { OPENAI_API_KEY: "saved" }), "");
});

test("the command box names apps as people do, not by process", () => {
  assert.equal(friendlyApp("msedge"), "Edge");
  assert.equal(friendlyApp("explorer"), "File Explorer");
  assert.equal(friendlyApp("ApplicationFrameHost"), "this app");
  assert.equal(friendlyApp("slack"), "Slack");
  assert.equal(friendlyApp("MyApp"), "MyApp");
});

test("a failed step says why in words, never as a code", () => {
  assert.equal(whyFailed("open_not_found"), "No app or folder has that name.");
  assert.equal(whyFailed("stale_target: another app came to the front"), "The screen changed first.");
  assert.equal(whyFailed("some_new_code"), "It didn't work.");
  assert.equal(whyFailed("The list did not react to the click."), "The list did not react to the click.");
  assert.equal(whyFailed(null), "");
});
