# yap

**Give your AI agent a voice: one it thinks before using.**

Most voice AI reads its text output aloud. yap does something else. Speaking is a *tool* your agent decides to use, the way a person does. It writes the details into a document, opens it on your screen, and says the part worth hearing:

> “I've finished the research. Short version: one OpenRouter key covers ElevenLabs and Fish Audio. The full write-up is open in your browser. Look at the highlighted part on pricing.”

It works with Claude Code, Codex, Cursor, Claude Desktop, Gemini CLI, Windsurf, OpenCode, and anything else that speaks MCP or can run a shell command.

```sh
curl -fsSL https://raw.githubusercontent.com/neethanwu/yap/main/install.sh | sh
```

Windows (PowerShell): `irm https://raw.githubusercontent.com/neethanwu/yap/main/install.ps1 | iex`

The installer downloads one file, connects yap to the agents it finds, and opens the settings page. It works straight away with your computer's built-in voice. Paste an OpenRouter key to choose from about 50 voice models.

## What the agent gets

| Tool | What it does |
|---|---|
| `speak(text, instructions?, wait?)` | Says something out loud. Returns immediately, so the agent keeps working. |
| `show(target, highlight?)` | Opens a file or URL. Markdown is rendered on the yap **stage**, scrolled to the highlighted quote, with live captions. |
| `stop_speaking()` | Stops all speech. |

The agent also gets **speaking instructions** (`yap guide` prints them): lead with the conclusion, keep it under N seconds, never read code, paths, or URLs aloud, put details in a document and point to them, and match the user's language. You set *when* it speaks (milestones, every turn, or only when asked), its personality, and its language on the settings page.

## Voices

| Provider | Why |
|---|---|
| **OpenRouter** (recommended) | One key reaches ElevenLabs, Fish Audio, Gemini, MiniMax, Qwen, Kokoro, Deepgram and more. yap reads its public catalog, so models and voices show up without extra setup. Some models are free. |
| ElevenLabs (direct) | Your own cloned voices and voice-library voices. |
| Fish Audio (direct) | Large community voice library with strong Chinese voices. Search it from the settings page. |
| Custom endpoint | Any OpenAI-compatible `/audio/speech` endpoint: OpenAI, or a local Kokoro-FastAPI or LM Studio server for fully offline use. |
| System voice | macOS `say`, Windows SAPI, or Linux espeak. Free, offline, zero setup. |

## How it works

```
 agent ──MCP stdio──▶ yap mcp ─┐
 agent ──shell──────▶ yap say ─┼─HTTP─▶ yap daemon (127.0.0.1:7927)
 browser ◀──────────────────────┘        ├─ speech queue: one voice for all agents, no talking over each other
                                         ├─ providers → audio → afplay / ffplay / mpv / PowerShell
                                         ├─ settings page  (/)
                                         └─ stage          (/stage) documents + highlight + captions
```

* **Single binary.** TypeScript compiled with `bun build --compile`. There are no runtime dependencies and nothing to install first. Audio plays through whatever the OS already has.
* **The daemon starts on demand.** The first `speak` call launches it in the background.
* **Low latency.** The first sentence is synthesized on its own and starts playing while the rest is still being generated.
* **Local and private.** The server binds to 127.0.0.1 only, and requests from other origins are rejected. Keys live in `~/.yap/config.json` (mode 600). The stage can only read files the agent explicitly showed.

## CLI

```
yap                  open settings
yap setup            connect to installed agents
yap say "text"       speak (also reads stdin; --style "calm", --wait)
yap show file.md --highlight "exact quote"
yap stop
yap guide            print the instructions agents receive
```

## Develop

```sh
bun install
bun run dev                      # daemon on :7927 with live source
bun run src/cli.ts say "hello"
bun run build:all                # cross-compile all platforms into dist/
```

Releases: push a `v*` tag. GitHub Actions builds the binaries and attaches them to the release, which is where `install.sh` downloads from.

MIT License
