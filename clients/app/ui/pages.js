import { h, icon, on } from "./dom.js";
import { KINDS, LANGUAGES, PROVIDERS, CLOUD_VOICES, SPEECH, missing } from "./copy.js";

export function morePages(app) {
  const { act, ask, button, caps, draw, go, keyRow, notice, savePrefs, setting, sure, toggle } = app;
  const here = (page) => app.page === page && draw();
  const state = (good, words) => h("span", { class: `state ${good ? "good" : ""}` }, good && icon("check"), words);
  const quiet = (text) => h("p", { class: "quiet" }, text);
  const options = (list, chosen) => list.map(([value, name]) => h("option", { value, selected: value === chosen }, name));
  const select = (change, ...children) => h("select", { class: "field wide", onchange: (e) => change(e.target.value) }, ...children);
  const form = (submit, ...children) => h("form", { class: "panel form", onsubmit: (e) => { e.preventDefault(); submit(); } }, ...children);
  const field = (id, label, hint, draft, key, props = {}) => {
    const el = h(props.rows ? "textarea" : "input", { class: "field", id, value: draft[key], autocomplete: "off", "aria-describedby": hint && `${id}-hint`, oninput: (e) => { draft[key] = e.target.value; }, ...props });
    return h("div", {}, h("label", { class: "field-label", for: id }, label), el, hint && h("small", { class: "quiet", id: `${id}-hint` }, hint));
  };


  let accounts = null;
  let asking = false;
  let signing = "";
  let leaving = "";
  let said = "";

  async function checkAccounts() {
    asking = true;
    accounts = (await ask("get_accounts")) || {};
    asking = false;
    here("accounts");
  }

  async function accountChanged() {
    await ask("restart_brain");
    await ask("get_snapshot");
    await checkAccounts();
  }

  async function signIn(id, name) {
    [signing, said] = [id, ""];
    draw();
    document.getElementById("cancel-sign-in")?.focus();
    const done = await ask("sign_in", { provider: id });
    signing = "";
    if (done) {
      said = `You are signed in to ${name}.`;
      here("accounts");
      await accountChanged();
    } else here("accounts");
  }

  async function signOut(id) {
    [leaving, said] = [id, ""];
    draw();
    const words = await ask("sign_out", { provider: id });
    leaving = "";
    if (words) {
      said = words;
      await accountChanged();
    } else here("accounts");
  }

  function account(id, name, line, vendor) {
    const on = accounts?.[id];
    const busy = Boolean(signing || leaving);
    const using = app.snap.planner?.startsWith(`${vendor}:`);
    return h("div", { class: "setting" },
      h("span", {}, name), h("small", {}, line),
      h("div", { class: "control" },
        accounts && !(signing === id) && state(on, on === undefined ? "Could not check" : on ? "Signed in" : "Signed out"),
        on && !using && h("button", { class: "button", type: "button", disabled: busy, "aria-label": `Use ${name}`, onclick: () => savePrefs({ provider: vendor, model: "" }) }, "Use it"),
        on
          ? h("button", { class: "button", type: "button", id: `a-${id}`, disabled: busy, "aria-label": `Sign out of ${name}`, onclick: () => signOut(id) }, leaving === id ? "Signing out" : "Sign out")
          : h("button", { class: "button", type: "button", id: `a-${id}`, disabled: busy || on === undefined, "aria-label": `Sign in to ${name}`, onclick: () => signIn(id, name) }, "Sign in")),
      signing === id && h("div", { class: "under waiting", role: "status" }, icon("wait"), h("span", { class: "grow" }, "Waiting for your browser. Finish signing in there, then come back."),
        h("button", { class: "button", type: "button", id: "cancel-sign-in", onclick: () => ask("cancel_sign_in") }, "Cancel")));
  }

  const CODEX = {
    ready: [true, "Signed in", "OpenDive can use it as the provider."],
    signedOut: [false, "Signed out", "To use it, run codex login in a terminal. Then come back here."],
    missing: [false, "Not found", "You only need it if you already use Codex."],
    unknown: [false, "No answer", "OpenDive could not tell whether Codex is signed in."],
  };


  const catalogs = {};
  async function loadModels(vendor) {
    catalogs[vendor] = [];
    const found = await ask("list_models", { vendor });
    if (found) catalogs[vendor] = found;
    if (document.activeElement?.id !== "c-Model") here("models");
  }


  let audio = null;
  let speech = null;
  let loading = null;
  let talking = false;

  async function loadAudio() {
    audio = { microphones: [], voices: [] };
    audio = (await ask("get_audio")) || audio;
    here("voice");
  }
  async function loadSpeech() {
    speech ??= { checking: true, available: true, installed: [] };
    speech = (await ask("get_speech_models")) || { failed: true, available: false, installed: [] };
    here("voice");
  }
  on("speechModel", ({ model, progress }) => {
    if (loading?.model !== model) return;
    loading.progress = progress;
    const bar = document.getElementById("download");
    if (bar) [bar.value, bar.nextElementSibling.textContent] = [progress, `${Math.round(progress * 100)}%`];
  });

  async function download(model) {
    loading = { model, progress: 0 };
    draw();
    document.getElementById("cancel-download")?.focus();
    await ask("install_speech_model", { model });
    loading = null;
    here("voice");
    await loadSpeech();
  }

  async function testVoice() {
    talking = true;
    draw();
    await ask("test_voice", { voice: app.snap.settings.voice, rate: app.snap.settings.voiceRate });
    talking = false;
    here("voice");
  }

  function speechRow(m) {
    const ready = speech.installed.includes(m.id);
    const busy = loading?.model === m.id;
    return h("div", { class: "setting" }, h("span", {}, m.name), h("small", {}, `${m.size}. ${m.line}`),
      h("div", { class: "control" }, !busy && !speech.checking && state(ready, speech.failed ? "Could not check" : ready ? "On this PC" : "Not downloaded"),
        !busy && (ready
          ? sure("Remove", `Delete ${m.size}?`, "Delete", async () => { await ask("remove_speech_model", { model: m.id }); await loadSpeech(); })
          : h("button", { class: "button", type: "button", id: `d-${m.id}`, disabled: Boolean(loading) || speech.checking || !speech.available, "aria-label": `Download ${m.name}`, onclick: () => download(m.id) }, "Download"))),
      busy && h("div", { class: "under progress-row" }, h("progress", { id: "download", class: "grow", value: loading.progress, max: 1, "aria-label": `Downloading ${m.name}` }), h("span", { class: "num" }, `${Math.round(loading.progress * 100)}%`),
        h("button", { class: "button", type: "button", id: "cancel-download", onclick: () => ask("cancel_speech_model") }, "Cancel")));
  }


  let library = null;
  let libraryAsked = false;
  let routine = null;
  let memory = null;
  let notes = null;
  let note = { app: "", text: "" };

  async function keep(page, name, args) {
    const answer = await ask(name, args);
    if (answer) {
      library = answer.library;
      if (name !== "get_library") answer.commands.forEach(app.tell);
    }
    here(page);
    return answer;
  }
  function loadLibrary(page) {
    if (!libraryAsked) keep(page, "get_library");
    libraryAsked = true;
  }
  async function keepNotes(name, args) {
    const answer = await ask(name, args);
    if (answer) notes = answer;
    here("memory");
    return answer;
  }

  function edit(from) {
    routine = from;
    go("routines");
    document.getElementById("r-name")?.focus();
  }
  const newRoutine = (done = {}) => edit({ before: null, name: "", request: "", target: "", on: true, steps: [], ...done, done });

  async function saveRoutine() {
    const { before, name, request, target, on: enabled, done } = routine;
    const steps = done?.steps && (request !== done.request || target !== done.target) ? [] : routine.steps;
    const saved = await ask("save_routine", { before, routine: { name, on: enabled, plan: { request, target, steps } } });
    if (saved) {
      routine = null;
      library = saved.library;
      saved.commands.forEach(app.tell);
    }
    here("routines");
    document.getElementById(saved ? "new-routine" : "r-name")?.focus();
  }

  const stepText = (s, request) => {
    if (s.action === "plan") return "Work out what to do here";
    if (s.action === "type") return `Type "${request.split(/\s+/)[s.word - 1]}" in ${s.label}`;
    return `${s.action === "focus" ? "Go to" : "Press"} ${s.label}`;
  };

  const routineForm = () => form(saveRoutine,
    h("h2", {}, routine.before ? "Change the routine" : "New routine"),
    field("r-name", "Name", "You start it with run and this name.", routine, "name", { maxlength: 80, required: true }),
    field("r-request", "What it should do", "", routine, "request", { rows: 3, maxlength: 512, required: true }),
    field("r-target", "App", "Like Notepad.", routine, "target", { maxlength: 256, required: true }),
    routine.done?.steps && h("div", {},
      h("h3", {}, "What it does"),
      h("ol", { class: "plan" }, routine.done.steps.map((s) => h("li", {}, stepText(s, routine.done.request)))),
      h("p", { class: "quiet" }, "Steps are planned again each time.")),
    h("div", { class: "buttons" }, h("button", { class: "button main" }, "Save"), button("Cancel", () => { routine = null; draw(); document.getElementById("new-routine")?.focus(); })));

  const routineRow = (r) => h("div", { class: "setting" },
    h("span", {}, r.name), h("small", {}, `In ${r.plan.target}: ${r.plan.request}`),
    h("div", { class: "control" },
      h("input", { type: "checkbox", role: "switch", class: "switch", id: `on-${r.name}`, "aria-label": `${r.name} is on`, checked: r.on, onchange: (e) => keep("routines", "save_routine", { before: r.name, routine: { ...r, on: e.target.checked } }) }),
      h("button", { class: "button", type: "button", "aria-label": `Edit ${r.name}`, onclick: () => edit({ before: r.name, name: r.name, on: r.on, ...r.plan }) }, "Edit"),
      sure("Delete", "Delete it?", "Delete", () => keep("routines", "remove_routine", { name: r.name }))));

  const views = {
    routines: () => {
      loadLibrary("routines");
      const all = library?.routines ?? [];
      return [
        h("h1", {}, "Routines"),
        quiet("A saved request for one app. Asks before risky steps."),
        routine ? routineForm() : h("div", { class: "buttons" }, h("button", { class: "button main", type: "button", id: "new-routine", disabled: !library, onclick: () => newRoutine() }, "New routine")),
        all.length > 0 && h("div", {}, all.map(routineRow)),
        all.length > 0 && h("p", { class: "quiet hint" }, `To run one, tick "Only share" for its app in the command box. Then type or say: run ${all[0].name}`),
        library && !all.length && !routine && h("div", { class: "empty" }, h("p", {}, "No routines yet. You can also make one from a request in History.")),
      ];
    },

    memory: () => {
      loadLibrary("memory");
      if (!notes) {
        notes = { apps: {}, enabled: true, checking: true };
        keepNotes("get_notes");
      }
      const draft = memory ?? { text: library?.memory ?? "" };
      const apps = Object.entries(notes.apps);
      const changed = () => draft.text.trim() !== (library?.memory ?? "");
      const save = h("button", { class: "button main", id: "save-memory", disabled: !changed() }, "Save");
      const count = h("span", { class: "quiet num" }, `${draft.text.length} / 2000`);
      const keepMemory = async (on, text) => { if (await keep("memory", "save_memory", { on, text })) { memory = null; here("memory"); } };
      const switchIt = toggle("Use this memory", "Off: kept, not sent.", library?.memoryOn ?? true, (on) => keepMemory(on, library.memory));
      return [
        h("h1", {}, "Memory"),
        quiet("Saved on this PC and sent with every request. No passwords."),
        h("div", {}, switchIt),
        h("form", { class: "form", onsubmit: (e) => { e.preventDefault(); keepMemory(library.memoryOn, draft.text); } },
          h("label", { class: "field-label", for: "remember" }, "What to remember"),
          h("textarea", { class: "field", id: "remember", rows: 5, maxlength: 2000, disabled: !library, value: draft.text, placeholder: "I write in British English. My invoices are in Documents, under Work.", oninput: (e) => { draft.text = e.target.value; memory = draft; save.disabled = !changed(); count.textContent = `${draft.text.length} / 2000`; } }),
          h("div", { class: "buttons" }, save, library?.memory && sure("Clear", "Forget all of it?", "Forget", () => keepMemory(library.memoryOn, "")), count)),
        h("h2", {}, "Notes for one app"),
        quiet("Followed only in that app. Up to 10 apps, 5 notes each."),
        !notes.enabled && quiet("Notes are turned off, so your model doesn't see them."),
        apps.length > 0 && h("div", {}, apps.map(([name, lines]) => h("div", { class: "setting" },
          h("span", {}, name), h("small", {}, h("ul", { class: "plain" }, lines.map((l) => h("li", { class: "text" }, l)))),
          h("div", { class: "control" }, button("Edit", () => {
            note = { app: name, text: lines.join("\n"), before: name };
            draw();
            document.getElementById("note-text").focus();
          }), sure("Delete", "Delete them?", "Delete", () => keepNotes("remove_notes", { appName: name })))))),
        noteForm(),
        apps.length > 1 && h("div", { class: "buttons" }, sure("Delete all notes", "Delete the notes of every app?", "Delete", () => keepNotes("clear_notes"))),
      ];
    },

    voice: () => {
      const s = app.snap.settings;
      if (!audio) loadAudio();
      if (!speech) loadSpeech();
      const mics = audio?.microphones ?? [];
      const gone = s.microphone && audio && !mics.some((m) => m.id === s.microphone);
      const local = SPEECH.find((m) => m.id === s.speech && m.local);
      const rows = SPEECH.filter((m) => m.local && (m === local || speech?.installed.includes(m.id) || loading?.model === m.id));
      const speed = h("span", { class: "num" }, `${s.voiceRate}x`);
      const cloud = app.snap.keys.OPENAI_API_KEY !== "missing";
      return [
        h("h1", {}, "Voice"),
        local && speech && !speech.checking && !speech.failed && !speech.installed.includes(local.id) && notice(speech.available ? `Download ${local.name} below, or OpenDive cannot understand speech.` : "This copy of OpenDive came without the parts that understand speech on this PC. Choose another option below."),
        h("div", {},
          toggle("Conversation", local ? "Off while speech stays on this PC. A conversation sends your voice to Gemini or OpenAI." : "Adds a mic button to the command box. Needs a Gemini or OpenAI key.", s.live, (live) => savePrefs({ live })),
          toggle("I use headphones", "Lets you talk over it while it speaks. Leave off with speakers, or it hears itself.", s.headphones, (headphones) => savePrefs({ headphones })),
          setting("Wait for me to finish", "How long you can pause before it answers.",
            select((ms) => savePrefs({ pauseMs: Number(ms) }), options([[300, "A short pause"], [700, "A longer pause"], [1200, "A long pause"]], s.pauseMs))),
          !app.snap.talkOpensLive && toggle("Hands-free", "Acts each time you pause. Best in a quiet room.", s.handsFree, (handsFree) => savePrefs({ handsFree })),
          setting("Talk", app.snap.talkOpensLive ? "Starts a conversation. Keys are under Shortcuts." : "Sends what you say. Keys are under Shortcuts.", button(caps(s.talkKey), () => go("shortcuts")))),
        h("h2", {}, "Hearing you"),
        h("div", {},
          setting("Microphone", gone ? "The one you chose is not connected, so OpenDive uses the Windows default." : "",
            select((microphone) => savePrefs({ microphone }), options([["", "Windows default"], gone && [s.microphone, "Not connected"], ...mics.map((m) => [m.id, m.name])].filter(Boolean), s.microphone))),
          setting("Speech to text", local ? "Your voice stays on this PC." : "Your voice goes to the company you choose here.",
            select((v) => savePrefs({ speech: v }), options([["", "Automatic"]], s.speech),
              h("optgroup", { label: "In the cloud" }, options(SPEECH.filter((m) => !m.local).map((m) => [m.id, m.name]), s.speech)),
              h("optgroup", { label: "On this PC" }, options(SPEECH.filter((m) => m.local).map((m) => [m.id, m.name]), s.speech)))),
          rows.map(speechRow),
          setting("Language", "Helps with short requests.", select((language) => savePrefs({ language }), options(LANGUAGES, s.language)))),
        h("h2", {}, "Answering you"),
        h("div", {},
          toggle("Speak answers", "Reads answers aloud. Esc twice silences it.", s.speak, (speak) => savePrefs({ speak })),
          setting("Voice", `${cloud ? "An OpenAI voice sends each answer to OpenAI and uses your key. " : ""}More voices: Windows Settings, Time and language, Speech.`,
            select((voice) => savePrefs({ voice }), options([["", "Windows default"], ...(audio?.voices ?? []).map((v) => [v.id, v.name])], s.voice),
              cloud && h("optgroup", { label: "OpenAI" }, options(CLOUD_VOICES, s.voice)))),
          setting("Speed", "", h("input", { type: "range", class: "range", min: 0.5, max: 2, step: 0.1, value: s.voiceRate, oninput: (e) => { speed.textContent = `${e.target.value}x`; }, onchange: (e) => savePrefs({ voiceRate: Number(e.target.value) }) }))),
        h("div", { class: "buttons" }, h("button", { class: "button", type: "button", id: "test-voice", disabled: talking, onclick: testVoice }, talking ? "Speaking" : "Test the voice"), h("span", { class: "quiet" }, "At ", speed)),
      ];
    },

    accounts: () => {
      if (!accounts && !asking) checkAccounts();
      const [good, word, line] = CODEX[accounts?.codex] ?? [false, accounts ? "No answer" : "", "The command line tool from OpenAI."];
      return [
        h("h1", {}, "Accounts"),
        quiet("Sign in to use a model without pasting a key. Your browser opens for it, and OpenDive never sees your password."),
        accounts && accounts.openrouter === undefined && !asking && quiet("OpenDive could not check your accounts, so this page cannot say which ones are signed in."),
        said && h("p", { class: "said", role: "status" }, icon("check"), h("span", {}, said)),
        h("div", {},
          account("openrouter", "OpenRouter", "Uses your OpenRouter credit.", "openrouter"),
          account("chatgpt", "ChatGPT", "Uses your ChatGPT plan. OpenAI allows this only in open-source builds of OpenDive.", "chatgpt-plan"),
          h("div", { class: "setting" }, h("span", {}, "Codex"), h("small", {}, line),
            h("div", { class: "control" }, word && state(good, word),
              good && !app.snap.planner?.startsWith("chatgpt:") && h("button", { class: "button", type: "button", "aria-label": "Use Codex", onclick: () => savePrefs({ provider: "chatgpt", model: "" }) }, "Use it")))),
        h("div", { class: "buttons" },
          h("button", { class: "button", type: "button", id: "check-accounts", disabled: asking || Boolean(signing || leaving), onclick: () => { checkAccounts(); draw(); } }, asking ? "Checking" : "Check again"),
          h("span", { class: "quiet", role: "status" }, asking ? "Checking accounts." : "")),
        app.snap.keys.OPENROUTER_API_KEY === "environment" && quiet("OpenDive uses the OpenRouter key from your environment before the one from a sign-in."),
        quiet("Claude and Gemini plans cannot be used from other apps. For those, add an API key under Models."),
      ];
    },

    models: () => {
      const s = app.snap.settings;
      const chosen = PROVIDERS.find((p) => p.id === s.provider);
      const models = catalogs[chosen?.id];
      if (chosen?.catalog && !models) loadModels(chosen.id);
      const keys = PROVIDERS.filter((p) => p.key && (!p.more || p === chosen || app.snap.keys[p.key] !== "missing"));
      const group = (kind) => h("optgroup", { label: KINDS[kind] }, PROVIDERS.filter((p) => p.kind === kind).map((p) => h("option", { value: p.id, selected: p === chosen }, p.name)));
      return [
        h("h1", {}, "Models"),
        !app.snap.planner && notice(missing(chosen, app.snap.keys)),
        h("div", {},
          setting("Provider", chosen ? "" : "Uses the first key or sign-in you have.",
            h("select", { class: "field wide", onchange: (e) => savePrefs({ provider: e.target.value, model: "" }) },
              h("option", { value: "" }, "Automatic"), Object.keys(KINDS).map(group))),
          chosen?.id === "openai-compatible" && setting("Server address", "Ends in /v1 on most servers.",
            h("input", { class: "field wide", type: "url", value: s.serverUrl, placeholder: "http://localhost:8000/v1", autocomplete: "off", spellcheck: "false", onchange: (e) => savePrefs({ serverUrl: e.target.value.trim() }) })),
          chosen && chosen.id !== "fake" && setting("Model", !chosen.model ? "The name your server uses for it. It has to take images." : models?.length ? "Type to search. Empty means the recommended one." : "Empty means the recommended one.",
            h("input", { class: "field wide", value: s.model, placeholder: chosen.model ?? "Model name", list: models?.length ? "models" : null, autocomplete: "off", spellcheck: "false", onchange: (e) => savePrefs({ model: e.target.value.trim() }) }))),
        models?.length && h("datalist", { id: "models" }, models.map((m) => h("option", { value: m.id }, m.tested ? `${m.name}, tested with OpenDive` : m.name))),
        app.snap.planner && h("p", { class: "quiet hint" }, "In use now: ", h("span", { class: "num text" }, app.snap.planner)),
        h("div", {}, setting("Spending limit", "In dollars. Stops new calls once spent. Resets on restart.",
          h("input", { class: "field num", type: "number", min: "0.01", step: "0.01", value: s.budgetUsd ?? "", placeholder: "No limit", onchange: (e) => savePrefs({ budgetUsd: e.target.value === "" ? null : Number(e.target.value) }) }))),
        h("h2", {}, "API keys"),
        quiet("Stored in Windows Credential Manager. Never shown again."),
        h("div", {}, keys.map(keyRow)),
      ].filter(Boolean);
    },
  };

  const noteForm = () => form(async () => {
    const lines = note.text.split("\n").map((l) => l.trim()).filter(Boolean);
    if (!(await keepNotes(note.before ? "replace_notes" : "add_notes", { appName: note.app, lines }))) return;
    note = { app: "", text: "" };
    here("memory");
    document.getElementById("note-app")?.focus();
  },
  field("note-app", "App", "", note, "app", { maxlength: 256, required: true, readonly: Boolean(note.before), placeholder: "Outlook" }),
  field("note-text", "Notes", "One on each line, up to 200 characters.", note, "text", { rows: 3, required: true, placeholder: "Sign emails with Best, Sam" }),
  h("div", { class: "buttons" }, h("button", { class: "button" }, note.before ? "Save notes" : "Add notes"),
    note.before && button("Cancel", () => { note = { app: "", text: "" }; draw(); document.getElementById("note-app").focus(); })));

  return { views, newRoutine };
}
