<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset=".github/readme/wordmark-dark.svg">
    <img src=".github/readme/wordmark.svg" alt="yap" width="220">
  </picture>
</p>

<p align="center">
  <b>Your agents, out loud.</b><br>
  Give the agents on your Mac a voice.
</p>

<p align="center">
  <a href="LICENSE"><img alt="License: MIT" src="https://img.shields.io/badge/license-MIT-314DE9"></a>
  <img alt="macOS 14.4 or later" src="https://img.shields.io/badge/macOS-14.4%2B-0E1015?logo=apple&logoColor=white">
  <img alt="Apple silicon and Intel" src="https://img.shields.io/badge/Apple%20silicon-Intel-0E1015">
  <img alt="Built with Rust" src="https://img.shields.io/badge/built%20with-Rust-0E1015?logo=rust&logoColor=white">
  <img alt="Works over MCP" src="https://img.shields.io/badge/works%20over-MCP-0E1015?logo=modelcontextprotocol&logoColor=white">
  <img alt="No account, no analytics" src="https://img.shields.io/badge/no%20account-no%20analytics-0E1015">
</p>

<p align="center">
  <img src=".github/readme/hero.webp" width="728" alt="Claude Code and Codex share one voice. Claude Code speaks while Codex waits its turn in yap's menu bar panel, then Codex speaks.">
</p>

<p align="center">
  <a href="https://neethanwu.com/yap">Website</a> · <a href="#install">Install</a> · <a href="#voices">Voices</a> · <a href="#private-by-design">Privacy</a> · <a href="CONTRIBUTING.md">Contributing</a>
</p>

yap lives in your Mac's menu bar and lets coding agents talk to you. Speaking is a tool the agent chooses to use, like a person would. It doesn't read its replies aloud. It says the part worth hearing: the result, a question it needs answered, or a short progress update.

> "Tests pass and the migration is done. One question: should old exports keep their file names?"

It works with Claude Code, Codex, the Claude app, Grok Build (formerly Cursor), GitHub Copilot, Windsurf, Kiro, Amp and Antigravity.

## Install

Paste this to your agent to install yap and let **only that agent** connect itself on a fresh install:

```text
Install yap on this Mac so you can talk to me out loud. Run this outside your sandbox, if you have one:
curl -fsSL https://releases.neethanwu.com/yap/install.sh | sh

If the installer reports "First install", use the printed yap path to run `yap agents`.
If your own entry is Off and no agent is Ready, connect only yourself with `yap connect <your-id>` using your ID from the first column. Verify with `yap agents`.
On updates, reinstalls, errors or any doubt about your identity, leave all connections alone.

Tell me what you connected and how to choose other agents in Settings → Agents. Remind me to add a speech service key in yap's settings myself (never ask me for it here) and start a new session. Source: https://github.com/neethanwu/yap
```

Or install from a terminal and choose all connections yourself:

```sh
curl -fsSL https://releases.neethanwu.com/yap/install.sh | sh
```

The installer checks the download's signature, puts yap in Applications and `yap` on your PATH, and opens yap. Running it alone leaves all agent connections untouched. Reinstalling or updating keeps your settings.

1. Open yap's settings from the menu bar, add a speech service key and pick a voice.
2. Under **Agents**, turn on any agents you want to use that aren't already **Ready**.
3. Start a new session with each agent you just connected.

Requires macOS 14.4 or later. yap updates itself in the background and installs an update only while nothing is being said.

## Voices

| Service | Why |
|---|---|
| **OpenRouter** | One key reaches ElevenLabs, Fish Audio, Gemini, MiniMax and more. |
| **ElevenLabs** | Your own cloned voices and the voice library. |
| **Fish Audio** | A large community voice library with strong Chinese voices. |

Keys are kept in your login keychain.

<p align="center">
  <img src=".github/readme/voice.jpg" width="728" alt="The Voice card in yap's settings: the voice Naomi from Fish Audio, its model and speed, and a Say it button.">
</p>

## Your agents

Turn any agent on or off in **Settings → Agents**. Off removes only what yap added. From a terminal, run `yap agents` to see agent IDs and connection status, then `yap connect <agent>` for each agent you choose (for example, `yap connect codex`).

<p align="center">
  <img src=".github/readme/agents.jpg" width="600" alt="The Agents list in yap's settings, with Claude Code, Codex and Antigravity ready and Grok Build off.">
</p>

### What each one gets

yap connects each agent with an MCP server (`yap mcp`), a skill that explains how to talk, and permission to use the tools without asking each time. It also adds one line about when to speak to the agent's global instructions, because many agents hide tools until they look for them. Where an agent has a rules folder, the line is a file of its own there; Codex and Amp get a marked line in their global `AGENTS.md`. Disconnecting takes it all out again.

| Tool | What it does |
|---|---|
| `speak` | Says a line out loud and returns at once. Questions go first, and updates are dropped if they wait too long. |
| `unsay` | Takes back the agent's own lines that haven't been heard yet. |
| `voice_status` | Shows what's playing, what's waiting and when you last pressed stop. |

One voice is shared by all your agents, so they take turns instead of talking over each other. In settings you choose how often they speak (chatty, balanced or quiet), the voice and its speed (1× is a natural speaking pace, set for each language), and whether other sounds get quieter while yap talks.

## CLI

```
yap                      open settings
yap say "text"           speak (also reads stdin; --style "calm", --no-wait)
yap stop                 stop talking and clear the queue
yap status               sound, voice, keys and whether yap is running
yap key set <service>    check a key and save it to the keychain
yap voices [service]     list voices
yap use <service>        switch service, model or voice
yap agents               list agents and whether yap is connected
yap connect <agent|all>  connect an agent: MCP server, permission, skill
yap disconnect <agent>   remove only what yap added
yap skill                print the skill agents receive
```

Services are `openrouter`, `elevenlabs` and `fish`.

## Private by design

- The server listens on 127.0.0.1 only and rejects requests from other origins.
- yap never stores or logs what an agent said.
- Text goes only to the speech service you chose.

## Develop

yap is a Rust workspace:

| Crate | What it holds |
|---|---|
| `yap-core` | Settings, speech queue, providers, the skill, agent setup |
| `yap-server` | HTTP API, events and the embedded pages |
| `yap-mcp` | The stdio MCP server |
| `yap-mac` | Menu bar, windows, login item |
| `yap` | The one binary |

```sh
cargo fmt --all --check && cargo clippy --workspace --all-targets -- -D warnings && cargo test --workspace
scripts/build.sh            # app for this Mac: target/release/yap.app
scripts/build-universal.sh  # universal binary
```

You don't need an Apple certificate or a speech service key to build yap and run its tests. [CONTRIBUTING.md](CONTRIBUTING.md) covers testing without touching your real setup, sending a pull request, and releasing your own version.

MIT License
