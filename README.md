<div align="center">

<img src="design/brand/app-icon.svg" width="72" alt="">

# OpenDive

Tell your Windows PC what you want done, and watch it do it.

[Website](https://rkothari3.github.io/opendive/) · [Set up](docs/setup.md) · [Benchmarks](BENCHMARKS.md)

<img src="site/media/demo.gif" width="900" alt="OpenDive draws a house in Paint from one typed request, with its command box showing each step">

<sub>One request, real speed: 30 seconds and about 4 cents with Gemini Flash.</sub>

</div>

Press **Ctrl+Shift+Space**, type a job in plain words, and OpenDive works through your apps one step at a time. It is free and open source. You bring the AI model, either with your own API key or running on your PC.

| It asks before risky steps | You pick the model and the budget |
|---|---|
| <img src="site/media/approve.png" width="430" alt="A yellow card asks before OpenDive touches a file. It cancels by itself if you do not answer"> | <img src="site/media/models.png" width="430" alt="The Models page in Settings, with a provider, a spending limit and API keys"> |
| No answer means no. Press **Esc** twice to stop it at any time. | Gemini, OpenAI, Anthropic, OpenRouter and more, or Ollama and LM Studio for free on your PC. |

## Four ways to work

| Mode | What it does |
|---|---|
| Preview | Lists the steps it would take and changes nothing. |
| Background | Works inside one app while you keep your mouse and keyboard. |
| Drive | Uses your real mouse and keyboard, once you allow it. Move the mouse to take over. |
| Guide | Points at what to click, and you do the clicking. |

## Before you try it

- This is an early build. It makes mistakes, so watch it, especially in Drive. Voice, Background and Drive are still being worked on.
- There is no installer to download yet. For now you [run it from source](docs/setup.md) on Windows 11.
- It sends your request and a picture of your screen to the model you pick. Tick **Only share this app** to black out everything else.
- It never reads password fields, and your keys stay in Windows Credential Manager. There is no telemetry.

[Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT licence](LICENSE)
