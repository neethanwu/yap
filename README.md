# yap

**Give your AI agents a voice.**

yap lives in your Mac's menu bar and lets coding agents talk to you. Speaking is a tool the agent chooses to use, like a person would. It doesn't read its replies aloud. It says the part worth hearing: the result, a question it needs answered, or a short progress update.

> "Tests pass and the migration is done. One question: should old exports keep their file names?"

It works with Claude Code, Codex, the Claude app, Grok Build (formerly Cursor), GitHub Copilot, Windsurf, Kiro, Amp and Antigravity.

Paste this to your agent, and it installs yap for you:

```text
Install yap on this Mac so you can talk to me out loud. Run this outside your sandbox, if you have one:
curl -fsSL https://releases.neethanwu.com/yap/install.sh | sh
Then tell me which agents it connected, and remind me to add a speech service key in yap's settings myself (never ask me for the key here) and to start a new session to hear you. Source: https://github.com/neethanwu/yap
```

Or run it in a terminal:

```sh
curl -fsSL https://releases.neethanwu.com/yap/install.sh | sh
```

The installer checks the download's signature, puts yap in Applications and `yap` on your PATH, connects the agents it finds, and opens yap. Add a key for a speech service and pick a voice. New agent sessions can speak right away. Sessions that were already open need a restart.

Requires macOS 14.4 or later. yap updates itself in the background and installs an update only while nothing is being said.

## Voices

| Service | Why |
|---|---|
| **OpenRouter** | One key reaches ElevenLabs, Fish Audio, Gemini, MiniMax and more. |
| **ElevenLabs** | Your own cloned voices and the voice library. |
| **Fish Audio** | A large community voice library with strong Chinese voices. |

Keys are kept in your login keychain.

## What the agent gets

yap connects each agent with an MCP server (`yap mcp`), a skill that explains how to talk, and permission to use the tools without asking each time. It also adds one line about when to speak to the agent's global instructions, because many agents hide tools until they look for them. Claude Code, Grok Build, Antigravity, GitHub Copilot and Kiro get it as a rules file of its own; Codex gets a marked line in `~/.codex/AGENTS.md`. Disconnecting takes it all out again.

| Tool | What it does |
|---|---|
| `speak` | Says a line out loud and returns at once. Questions go first, and updates are dropped if they wait too long. |
| `unsay` | Takes back the agent's own lines that haven't been heard yet. |
| `voice_status` | Shows what's playing, what's waiting and when you last pressed stop. |

One voice is shared by all your agents, so they take turns instead of talking over each other. In settings you choose how often they speak (chatty, balanced or quiet), the voice and its speed, and whether other sounds get quieter while yap talks.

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
scripts/build.sh            # signed app for this Mac: target/release/yap.app
scripts/build-universal.sh  # universal binary
```

To test without touching your real setup, set `YAP_HOME`, `YAP_PORT` and `YAP_AGENT_HOME` to scratch values.

MIT License
