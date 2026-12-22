# Set up OpenDive

## Run it from source

You need Windows 11, [Git](https://git-scm.com), [uv](https://docs.astral.sh/uv/) and Node.js. For the app window you also need [Rust](https://rustup.rs).

1. Get the code and install it. In PowerShell:

   ```powershell
   git clone https://github.com/rkothari3/opendive
   cd opendive
   uv venv --python 3.12 .venv
   uv pip install -e .
   ```

2. Try the demo. It needs no key and no network, and it presses nothing:

   ```powershell
   .venv\Scripts\opendive run --provider fake:demo --decider local --text hi
   ```

3. Save a model key. It is typed hidden and stored in Windows Credential Manager:

   ```powershell
   .venv\Scripts\opendive key set gemini
   ```

   Use `openai`, `anthropic` or `openrouter` for other providers. Or start Ollama or LM Studio on this PC and skip the key.

4. Start the app window:

   ```powershell
   $env:OPENDIVE_BRAIN = "$PWD\.venv\Scripts\opendive.exe"
   $env:CARGO_TARGET_DIR = "C:\ft"    # short path; long paths make the linker fail (LNK1104)
   cargo run --release --manifest-path clients\Cargo.toml -p opendive-app
   ```

5. On first run, setup shows who gets your screen, voice and text. Nothing is sent until you agree.
6. Press **Ctrl+Shift+Space** to open the command box and type a request, such as `open the Downloads folder`. Pick Preview first to see the steps before anything changes. Change the shortcuts under **Settings > Shortcuts**. Hold-to-talk on **Ctrl+Alt+Space** is still in progress.

The command line starts in Preview. Add `--live` to act for real.

## Models and keys

| Provider | How to connect | Notes |
|---|---|---|
| Google Gemini | API key, `GEMINI_API_KEY` | Found first when several keys exist |
| OpenAI | API key, `OPENAI_API_KEY` | |
| Anthropic | API key, `ANTHROPIC_API_KEY` | |
| OpenRouter | API key, `OPENROUTER_API_KEY` | One key, many models. `opendive models --provider openrouter` lists them |
| Vercel AI Gateway | API key, `AI_GATEWAY_API_KEY` | |
| DeepSeek | API key, `DEEPSEEK_API_KEY` | |
| Ollama | Runs on this PC | No key and no per-call bill |
| LM Studio | Runs on this PC | No key and no per-call bill |
| vLLM | Runs on this PC | Type the name of the model your server runs |
| OpenAI-compatible server | API key, `OPENAI_COMPATIBLE_API_KEY`, and a server address ending in `/v1` | The model must accept pictures |

Pick a provider under **Settings > Models**, or pass `--provider vendor:model` on the command line, for example `--provider gemini:gemini-3.8-flash`.

With no choice from you, OpenDive uses the first key it finds, in the order above. If there is no key, it uses a running Ollama or LM Studio. An environment variable such as `GEMINI_API_KEY` beats a saved key.

A second model, the safety checker, reviews each step before it runs. It defaults to the same company as your model. Set it to `local` to use offline rules instead.

To keep everything on your PC, use Ollama, LM Studio or vLLM, and set the safety checker to `local`.

## Good to know

- Windows hides key presses from OpenDive while a window running as administrator is in front, so Esc cannot stop it there. Click another window, then press Esc.
- Windows blocks input to administrator windows unless OpenDive runs as administrator too.
- Run logs stay in the `runs\` folder on your PC. They include the text OpenDive types, so keep that folder private.
- The installer puts OpenDive in `%LOCALAPPDATA%\Programs\OpenDive` for your user only. It does not need administrator rights.
