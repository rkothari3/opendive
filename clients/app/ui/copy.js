
export const PHASES = {
  idle: "Ready",
  listening: "Listening",
  speaking: "Speaking",
  thinking: "Thinking",
  acting: "Working",
  confirm: "Waiting for you",
  done: "Done",
  asking: "Has a question",
  error: "Something went wrong",
  stopped: "Stopped",
};

export const MODES = [
  { id: "dry-run", name: "Preview", line: "Lists the steps it would take. Nothing on your PC changes." },
  { id: "background", name: "Background", line: "Works inside the app while you keep your mouse and keyboard." },
  { id: "drive", name: "Drive", line: "Uses your mouse and keyboard. Move the mouse or press a key to take over." },
  { id: "guide", name: "Guide", line: "Points at what to click and explains it. You do the clicking." },
];

export const DRIVE_CONSENT = {
  title: "Let OpenDive use your mouse and keyboard?",
  line: "It asks before it sends, deletes, buys or publishes anything. Move the mouse, press a key or press Esc twice, and it stops.",
};

export const STOPPED_BY = {
  mouse: "You moved the mouse, so OpenDive stopped.",
  keyboard: "You pressed a key, so OpenDive stopped.",
  you: "Nothing more will happen.",
};

// Why a step failed, for a person. The engine sends `code` or `code: reason`.
const WHY = {
  open_not_found: "No app or folder has that name.",
  open_scheme_refused: "OpenDive can't open that kind of link.",
  open_invalid_url: "That link doesn't work.",
  stale_target: "The screen changed first.",
  not_applied: "The app didn't react.",
  no_target_app: "No app was ready for it.",
  off_target_app: "That app isn't shared.",
  off_target_window: "The app wasn't in front.",
  off_target_element: "That item isn't in this app.",
  element_disabled: "That control is turned off right now.",
  uia: "The app didn't answer.",
  bad_command: "OpenDive couldn't do that here.",
};
export function whyFailed(detail) {
  if (!detail) return "";
  const code = /^[a-z]+(?:_[a-z]+)*(?=:|$)/.exec(detail)?.[0];
  return WHY[code] ?? (code?.includes("_") ? "It didn't work." : detail);
}

export const FIXES = {
  model: { label: "Choose a model", page: "models" },
  missing_key: { label: "Open Models", page: "models" },
  budget: { label: "Change the limit", page: "models" },
  sharing: { label: "See what is shared", page: "privacy" },
  drive: { label: "Open Safety", page: "safety" },
};

export const PROVIDERS = [
  { id: "gemini", name: "Google Gemini", kind: "key", key: "GEMINI_API_KEY", model: "gemini-3.8-flash" },
  { id: "openai", name: "OpenAI", kind: "key", key: "OPENAI_API_KEY", model: "gpt-6.1-terra" },
  { id: "anthropic", name: "Anthropic", kind: "key", key: "ANTHROPIC_API_KEY", model: "claude-sonnet-5-5" },
  { id: "openrouter", name: "OpenRouter", kind: "key", key: "OPENROUTER_API_KEY", model: "google/gemini-3.8-flash", catalog: true },
  { id: "vercel", name: "Vercel AI Gateway", kind: "key", key: "AI_GATEWAY_API_KEY", model: "google/gemini-3.8-flash", catalog: true, more: true },
  { id: "deepseek", name: "DeepSeek", kind: "key", key: "DEEPSEEK_API_KEY", model: "deepseek-flash", more: true },
  { id: "chatgpt-plan", name: "ChatGPT plan", kind: "account", key: null, model: "gpt-6.1-sol", more: true },
  { id: "chatgpt", name: "ChatGPT plan, through Codex", kind: "account", key: null, model: "Codex's own choice", more: true },
  { id: "ollama", name: "Ollama, on this PC", kind: "local", key: null, model: "qwen3-vl:8b" },
  { id: "lmstudio", name: "LM Studio, on this PC", kind: "local", key: null, model: "qwen3-vl:8b" },
  { id: "vllm", name: "vLLM, on this PC", kind: "local", key: null, model: null, more: true },
  { id: "openai-compatible", name: "OpenAI-compatible server", kind: "server", key: "OPENAI_COMPATIBLE_API_KEY", model: null, more: true },
  { id: "fake", name: "Demo, no key needed", kind: "local", key: null, model: "demo", more: true },
];
export const KINDS = { key: "With an API key", account: "With an account", local: "On this PC", server: "Your own server" };

export const DEMO_LINE = "The demo is a script. It shows how OpenDive plans a task and it never clicks or types.";
export const demoBlocks = (provider, mode) => provider === "fake" && (mode === "background" || mode === "drive");

export function missing(provider, keys) {
  if (!provider) return "Add a key below, sign in under Accounts, or choose a model that runs on this PC.";
  if (provider.id === "chatgpt-plan") return "Sign in to ChatGPT under Accounts first.";
  if (!provider.model) return "Type the name of the model your server runs.";
  return provider.key && keys[provider.key] === "missing" ? `${provider.name} needs a key. Add it below.` : "";
}

export const CLOUD_VOICES = ["alloy", "ash", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer"]
  .map((name) => [`openai:${name}`, name[0].toUpperCase() + name.slice(1)]);

export const SPEECH = [
  { id: "gemini:gemini-3.5-transcribe", name: "Google Gemini" },
  { id: "openai:gpt-transcribe", name: "OpenAI" },
  { id: "parakeet:v3", name: "Parakeet v3", size: "670 MB", line: "Finds your language by itself, for European languages.", local: true },
  { id: "canary:180m-flash", name: "Canary 180M", size: "580 MB", line: "English, German, Spanish and French. Set the language below.", local: true },
  { id: "whisper:small", name: "Whisper small", size: "250 MB", line: "Most languages, and the smallest download.", local: true },
  { id: "whisper:turbo", name: "Whisper turbo", size: "1.1 GB", line: "Most languages, and slower than the small one.", local: true },
];

export const LANGUAGES = [
  ["", "Detect it"], ["en", "English"], ["ar", "Arabic"], ["bn", "Bengali"], ["zh", "Chinese"], ["cs", "Czech"], ["da", "Danish"], ["nl", "Dutch"],
  ["fi", "Finnish"], ["fr", "French"], ["de", "German"], ["el", "Greek"], ["gu", "Gujarati"], ["he", "Hebrew"], ["hi", "Hindi"], ["hu", "Hungarian"],
  ["id", "Indonesian"], ["it", "Italian"], ["ja", "Japanese"], ["ko", "Korean"], ["no", "Norwegian"], ["pl", "Polish"], ["pt", "Portuguese"],
  ["ro", "Romanian"], ["ru", "Russian"], ["es", "Spanish"], ["sv", "Swedish"], ["ta", "Tamil"], ["th", "Thai"], ["tr", "Turkish"], ["uk", "Ukrainian"],
  ["ur", "Urdu"], ["vi", "Vietnamese"],
];

export const list = (names) =>
  names.length < 2 ? (names[0] ?? "") : `${names.slice(0, -1).join(", ")} and ${names.at(-1)}`;

export const sharing = (recipients) =>
  recipients.length
    ? `While it works, OpenDive sends pictures of your screen, the text in the app you are using and your voice to ${list(recipients)}.`
    : "Your model runs on this PC, so your screen, voice and text stay here.";

// Same names as friendly_app in src/opendive/commands.py. Display only: the scope itself keeps the process name.
const FRIENDLY_APPS = { msedge: "Edge", explorer: "File Explorer", chrome: "Chrome", firefox: "Firefox", notepad: "Notepad", winword: "Word", excel: "Excel", powerpnt: "PowerPoint", outlook: "Outlook", code: "VS Code", windowsterminal: "Terminal", systemsettings: "Settings", calculatorapp: "Calculator", applicationframehost: "this app" };
export function friendlyApp(name) {
  const n = String(name ?? "").trim().replace(/\.exe$/i, "");
  return FRIENDLY_APPS[n.toLowerCase()] ?? (n === n.toLowerCase() ? n.charAt(0).toUpperCase() + n.slice(1) : n);
}
