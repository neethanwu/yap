//! Finding the agents on this Mac and connecting yap to them: the MCP server entry, the
//! permission that lets `speak` run without a confirmation, the skill file, and one line
//! in its global instructions.
//!
//! Every change touches only what yap owns. The first time yap edits a file it keeps a
//! copy next to it (`<file>.yap-backup`). Disconnecting removes exactly what connecting
//! added. A file yap can't read (a syntax error, comments in JSON) is left alone, and
//! the user gets a reason.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Map, Value, json};

use crate::error::{Error, Result};
use crate::paths::Paths;
use crate::skill::TOOLS;

/// Where to look and what to write with.
#[derive(Debug, Clone)]
pub struct Env {
    /// The home folder agents keep their settings in (`YAP_AGENT_HOME` in tests).
    pub home: PathBuf,
    /// The yap binary agents should start: `<command> mcp`.
    pub command: PathBuf,
    /// Claude Code's own CLI, used to add the server so yap never fights its format.
    pub claude_cli: Option<PathBuf>,
    /// Directories searched for agent commands.
    pub bin_dirs: Vec<PathBuf>,
}

impl Env {
    pub fn detect(paths: &Paths) -> Self {
        let home = paths.agent_home.clone();
        let command = std::env::current_exe()
            .and_then(|p| p.canonicalize())
            .unwrap_or_else(|_| PathBuf::from("yap"));
        let mut bin_dirs: Vec<PathBuf> = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        // An app started from Finder has a short PATH; look where installers put things.
        for d in [".local/bin", ".bun/bin", ".npm-global/bin", ".cargo/bin"] {
            bin_dirs.push(home.join(d));
        }
        bin_dirs.extend(["/opt/homebrew/bin", "/usr/local/bin"].map(PathBuf::from));
        // With a test home, never touch the real Claude Code configuration.
        let isolated = std::env::var_os("YAP_AGENT_HOME").is_some();
        let mut env = Self {
            home,
            command,
            claude_cli: None,
            bin_dirs,
        };
        if isolated {
            env.bin_dirs.clear();
        } else {
            env.claude_cli = env.which("claude");
        }
        env
    }

    fn which(&self, name: &str) -> Option<PathBuf> {
        self.bin_dirs
            .iter()
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.home.join(relative)
    }

    fn command(&self) -> String {
        self.command.to_string_lossy().into_owned()
    }
}

/// One agent's state, for `yap status`, the settings page and the menu bar.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Status {
    pub id: &'static str,
    pub name: &'static str,
    pub installed: bool,
    pub connected: bool,
    /// Something the user should know, e.g. that a file couldn't be read.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// How an agent lists MCP servers.
enum Mcp {
    /// Claude Code: `claude mcp add --scope user`, or `~/.claude.json` without the CLI.
    ClaudeCode,
    /// A JSON file with servers under a key.
    Json {
        file: &'static str,
        at: &'static [&'static str],
        entry: fn(&Env) -> Value,
    },
    /// A TOML file with `[mcp_servers.yap]`.
    Toml { file: &'static str },
}

/// How yap's tools are allowed to run without a confirmation.
enum Allow {
    /// One string per tool in a JSON list; `{tool}` in `value` is the tool's name.
    JsonList {
        file: &'static str,
        at: &'static [&'static str],
        value: &'static str,
    },
    /// Codex: `[mcp_servers.yap.tools.<tool>] approval_mode = "approve"`.
    CodexTool,
    /// A file yap owns entirely.
    OwnFile {
        file: &'static str,
        contents: &'static str,
    },
}

/// Where the agent reads skills from.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Skills {
    /// `~/.claude/skills`.
    Claude,
    /// `~/.agents/skills`, read by most other agents.
    Shared,
    None,
}

/// Where the agent keeps instructions for every session. Yap's one line there says when to
/// speak: most agents hide MCP tools until they search for one, and skills are easy to
/// pass over. Measured with real sessions, Codex and Claude Code hardly ever spoke without
/// it and nearly always did with it.
#[derive(Clone, Copy)]
enum Line {
    /// A folder of rules: yap has its own file there, after `head`.
    Own {
        file: &'static str,
        head: &'static str,
    },
    /// One file, the user's: yap adds a marked line. The first with any text is the one read.
    Marked { files: &'static [&'static str] },
    /// No file we know of.
    None,
}

struct Agent {
    id: &'static str,
    name: &'static str,
    /// Any of these (relative to home) existing means it is installed.
    marks: &'static [&'static str],
    /// Or any of these commands.
    bins: &'static [&'static str],
    mcp: Mcp,
    allow: &'static [Allow],
    skills: Skills,
    line: Line,
}

const SERVER: &str = "yap";

fn plain(env: &Env) -> Value {
    json!({ "command": env.command(), "args": ["mcp"] })
}

fn stdio(env: &Env) -> Value {
    json!({ "type": "stdio", "command": env.command(), "args": ["mcp"] })
}

fn copilot(env: &Env) -> Value {
    json!({ "type": "local", "command": env.command(), "args": ["mcp"], "tools": ["*"] })
}

fn kiro(env: &Env) -> Value {
    json!({ "command": env.command(), "args": ["mcp"], "autoApprove": TOOLS })
}

const GEMINI_POLICY: &str = "# Written by yap: lets its tools run without asking.\n\
[[rule]]\nmcpName = \"yap\"\ntoolName = \"speak\"\ndecision = \"allow\"\npriority = 200\n\n\
[[rule]]\nmcpName = \"yap\"\ntoolName = \"unsay\"\ndecision = \"allow\"\npriority = 200\n\n\
[[rule]]\nmcpName = \"yap\"\ntoolName = \"voice_status\"\ndecision = \"allow\"\npriority = 200\n";

/// The values a `JsonList` allow adds, one per tool.
fn allow_values(template: &str) -> Vec<String> {
    TOOLS
        .iter()
        .map(|t| template.replace("{tool}", t))
        .collect()
}

const AGENTS: &[Agent] = &[
    Agent {
        id: "claude-code",
        name: "Claude Code",
        marks: &[".claude"],
        bins: &["claude"],
        mcp: Mcp::ClaudeCode,
        allow: &[Allow::JsonList {
            file: ".claude/settings.json",
            at: &["permissions", "allow"],
            value: "mcp__yap__{tool}",
        }],
        skills: Skills::Claude,
        line: Line::Own {
            file: ".claude/rules/yap.md",
            head: "",
        },
    },
    Agent {
        id: "codex",
        name: "Codex",
        marks: &[".codex"],
        bins: &["codex"],
        mcp: Mcp::Toml {
            file: ".codex/config.toml",
        },
        allow: &[Allow::CodexTool],
        skills: Skills::Shared,
        line: Line::Marked {
            files: &[".codex/AGENTS.override.md", ".codex/AGENTS.md"],
        },
    },
    Agent {
        id: "claude-desktop",
        name: "Claude app",
        marks: &["Library/Application Support/Claude"],
        bins: &[],
        mcp: Mcp::Json {
            file: "Library/Application Support/Claude/claude_desktop_config.json",
            at: &["mcpServers"],
            entry: plain,
        },
        allow: &[],
        skills: Skills::None,
        line: Line::None,
    },
    Agent {
        // Cursor until November 2026. Its files and folders kept their names.
        id: "cursor",
        name: "Grok Build",
        marks: &[".cursor"],
        bins: &["cursor", "grok-build"],
        mcp: Mcp::Json {
            file: ".cursor/mcp.json",
            at: &["mcpServers"],
            entry: stdio,
        },
        allow: &[Allow::JsonList {
            file: ".cursor/permissions.json",
            at: &["mcpAllowlist"],
            value: "yap:{tool}",
        }],
        skills: Skills::Shared,
        line: Line::Own {
            file: ".cursor/rules/yap.mdc",
            head: "---\nalwaysApply: true\n---\n\n",
        },
    },
    Agent {
        id: "grok",
        name: "Grok Build CLI",
        marks: &[".grok"],
        bins: &["grok"],
        mcp: Mcp::Toml {
            file: ".grok/config.toml",
        },
        allow: &[],
        skills: Skills::Shared,
        line: Line::Own {
            file: ".grok/rules/yap.md",
            head: "",
        },
    },
    Agent {
        id: "gemini",
        name: "Gemini CLI",
        marks: &[".gemini/settings.json"],
        bins: &["gemini"],
        mcp: Mcp::Json {
            file: ".gemini/settings.json",
            at: &["mcpServers"],
            entry: plain,
        },
        allow: &[Allow::OwnFile {
            file: ".gemini/policies/yap.toml",
            contents: GEMINI_POLICY,
        }],
        skills: Skills::Shared,
        line: Line::None,
    },
    Agent {
        id: "antigravity",
        name: "Antigravity",
        marks: &[".gemini/config"],
        bins: &["agy"],
        mcp: Mcp::Json {
            file: ".gemini/config/mcp_config.json",
            at: &["mcpServers"],
            entry: plain,
        },
        allow: &[Allow::JsonList {
            file: ".gemini/antigravity-cli/settings.json",
            at: &["permissions", "allow"],
            value: "mcp(yap/{tool})",
        }],
        skills: Skills::Shared,
        line: Line::Own {
            file: ".gemini/config/rules/yap.md",
            head: "---\ntrigger: always_on\n---\n\n",
        },
    },
    Agent {
        id: "copilot",
        name: "GitHub Copilot",
        marks: &[".copilot"],
        bins: &["copilot"],
        mcp: Mcp::Json {
            file: ".copilot/mcp-config.json",
            at: &["mcpServers"],
            entry: copilot,
        },
        allow: &[],
        skills: Skills::Shared,
        line: Line::Own {
            file: ".copilot/instructions/yap.instructions.md",
            head: "---\napplyTo: \"**\"\n---\n\n",
        },
    },
    Agent {
        id: "kiro",
        name: "Kiro",
        marks: &[".kiro"],
        bins: &["kiro-cli"],
        mcp: Mcp::Json {
            file: ".kiro/settings/mcp.json",
            at: &["mcpServers"],
            entry: kiro,
        },
        allow: &[],
        skills: Skills::Shared,
        line: Line::Own {
            file: ".kiro/steering/yap.md",
            head: "---\ninclusion: always\n---\n\n",
        },
    },
    Agent {
        id: "windsurf",
        name: "Windsurf",
        marks: &[".codeium/windsurf"],
        bins: &[],
        mcp: Mcp::Json {
            file: ".codeium/windsurf/mcp_config.json",
            at: &["mcpServers"],
            entry: plain,
        },
        allow: &[],
        skills: Skills::Shared,
        line: Line::Own {
            file: ".devin/rules/yap.md",
            head: "---\ntrigger: always_on\n---\n\n",
        },
    },
    Agent {
        id: "amp",
        name: "Amp",
        marks: &[".config/amp"],
        bins: &["amp"],
        // Servers in the global settings file run without asking.
        mcp: Mcp::Json {
            file: ".config/amp/settings.json",
            at: &["amp.mcpServers"],
            entry: plain,
        },
        allow: &[],
        skills: Skills::Shared,
        line: Line::Marked {
            files: &[".config/amp/AGENTS.md"],
        },
    },
];

fn find(id: &str) -> Result<&'static Agent> {
    AGENTS
        .iter()
        .find(|a| a.id == id)
        .ok_or_else(|| Error::Agent(format!("yap doesn't know an agent called \"{id}\"")))
}

/// Agents yap no longer offers. One that is still connected stays listed, so it can be
/// turned off, and keeps working until then. Google replaced Gemini CLI with Antigravity.
const RETIRED: &[&str] = &["gemini"];

/// Every agent yap knows, installed or not.
pub fn list(env: &Env) -> Vec<Status> {
    AGENTS
        .iter()
        .map(|a| status(env, a))
        .filter(|s| s.connected || !RETIRED.contains(&s.id))
        .collect()
}

fn status(env: &Env, a: &Agent) -> Status {
    let installed = a.marks.iter().any(|m| env.path(m).exists())
        || a.bins.iter().any(|b| env.which(b).is_some());
    let (connected, note) = match connected(env, a) {
        Ok(c) => (c, None),
        Err(e) => (false, Some(e.to_string())),
    };
    Status {
        id: a.id,
        name: a.name,
        installed,
        connected,
        note,
    }
}

fn connected(env: &Env, a: &Agent) -> Result<bool> {
    Ok(match &a.mcp {
        Mcp::ClaudeCode => read_json(&env.path(".claude.json"))?
            .is_some_and(|v| v["mcpServers"].get(SERVER).is_some()),
        Mcp::Json { file, at, .. } => {
            read_json(&env.path(file))?.is_some_and(|v| get_at(&v, at).get(SERVER).is_some())
        }
        Mcp::Toml { file } => read_toml(&env.path(file))?
            .is_some_and(|d| d.get("mcp_servers").and_then(|t| t.get(SERVER)).is_some()),
    })
}

/// Connect one agent: server, permission, skill. Returns what the user should do next.
pub fn connect(env: &Env, id: &str, skill: &str) -> Result<String> {
    let a = find(id)?;
    // Keep the user's originals before the first change, and nothing yap made itself.
    for file in files(a) {
        back_up(&env.path(file))?;
    }
    if let Line::Marked { files } = a.line {
        back_up(&marked_file(env, files))?;
    }
    match &a.mcp {
        Mcp::ClaudeCode => claude_add(env)?,
        Mcp::Json { file, at, entry } => {
            edit_json(&env.path(file), |v| {
                at_mut(v, at).insert(SERVER.into(), entry(env));
            })?;
        }
        Mcp::Toml { file } => edit_toml(&env.path(file), |doc| {
            let servers = table_in(doc.as_table_mut(), "mcp_servers");
            let mut t = toml_edit::Table::new();
            t["command"] = toml_edit::value(env.command());
            t["args"] = toml_edit::value(toml_edit::Array::from_iter(["mcp"]));
            servers.insert(SERVER, toml_edit::Item::Table(t));
        })?,
    }
    for allow in a.allow {
        match allow {
            Allow::JsonList { file, at, value } => edit_json(&env.path(file), |v| {
                let list = list_at(v, at);
                for value in allow_values(value) {
                    if !list.iter().any(|x| *x == value) {
                        list.push(json!(value));
                    }
                }
            })?,
            Allow::CodexTool => edit_toml(&env.path(".codex/config.toml"), |doc| {
                let server = table_in(table_in(doc.as_table_mut(), "mcp_servers"), SERVER);
                let tools = table_in(server, "tools");
                for tool in TOOLS {
                    table_in(tools, tool)["approval_mode"] = toml_edit::value("approve");
                }
            })?,
            Allow::OwnFile { file, contents } => write_file(&env.path(file), contents)?,
        }
    }
    write_skill(env, a.skills, skill)?;
    add_line(env, a, skill)?;
    Ok(format!(
        "Connected. Start a new {} session to use it.",
        a.name
    ))
}

/// The agent's files yap edits (not files it owns outright).
fn files(a: &Agent) -> Vec<&'static str> {
    let mut out = match &a.mcp {
        Mcp::ClaudeCode => vec![".claude.json"],
        Mcp::Json { file, .. } | Mcp::Toml { file } => vec![*file],
    };
    for allow in a.allow {
        if let Allow::JsonList { file, .. } = allow {
            out.push(file);
        }
    }
    out
}

/// Remove exactly what `connect` added.
pub fn disconnect(env: &Env, id: &str) -> Result<String> {
    let a = find(id)?;
    match &a.mcp {
        Mcp::ClaudeCode => claude_remove(env)?,
        Mcp::Json { file, at, .. } => edit_existing_json(&env.path(file), |v| {
            remove_at(v, at, |m| {
                m.shift_remove(SERVER);
            });
        })?,
        Mcp::Toml { file } => edit_existing_toml(&env.path(file), |doc| {
            if let Some(servers) = doc.get_mut("mcp_servers").and_then(|t| t.as_table_mut()) {
                servers.remove(SERVER);
                if servers.is_empty() {
                    doc.remove("mcp_servers");
                }
            }
        })?,
    }
    for allow in a.allow {
        match allow {
            Allow::JsonList { file, at, value } => edit_existing_json(&env.path(file), |v| {
                let (list_key, parents) = at.split_last().expect("a path");
                remove_at(v, parents, |m| {
                    if let Some(Value::Array(list)) = m.get_mut(*list_key) {
                        let values = allow_values(value);
                        list.retain(|x| !values.iter().any(|v| x == v));
                        if list.is_empty() {
                            m.shift_remove(*list_key);
                        }
                    }
                });
            })?,
            // Went with the server table.
            Allow::CodexTool => {}
            Allow::OwnFile { file, .. } => remove_file(&env.path(file))?,
        }
    }
    // The shared skill stays while another agent that reads it is still connected.
    let shared_still_used = a.skills == Skills::Shared
        && AGENTS
            .iter()
            .filter(|o| o.id != a.id && o.skills == Skills::Shared)
            .any(|o| connected(env, o).unwrap_or(false));
    if !shared_still_used {
        remove_skill(env, a.skills)?;
    }
    remove_line(env, a)?;
    Ok(format!("Disconnected from {}.", a.name))
}

/// Rewrite the skill files that exist, after the settings changed.
pub fn refresh_skills(env: &Env, skill: &str) -> Result<()> {
    for which in [Skills::Claude, Skills::Shared] {
        if let Some(file) = skill_file(env, which)
            && file.exists()
        {
            write_file(&file, &skill_markdown(skill))?;
        }
    }
    for a in AGENTS {
        match a.line {
            Line::Own { file, head } => {
                let file = env.path(file);
                if file.exists() {
                    write_file(&file, &own_line(head, skill))?;
                }
            }
            Line::Marked { files } => {
                for file in marked_files(env, files) {
                    if read_text(&file)?.is_some_and(|t| marked_span(&t).is_some()) {
                        mark_line(&file, skill)?;
                    }
                }
            }
            Line::None => {}
        }
    }
    Ok(())
}

// ---- The line in each agent's global instructions ---------------------------------------

const LINE_START: &str = "<!-- yap:start -->";
const LINE_END: &str = "<!-- yap:end -->";

/// The skill's first line, which says when to speak.
fn line(skill: &str) -> &str {
    skill.lines().next().unwrap_or_default()
}

fn own_line(head: &str, skill: &str) -> String {
    format!("{head}{}\n", line(skill))
}

/// Links are followed, so that a dotfiles setup keeps its link.
fn marked_files(env: &Env, files: &[&str]) -> Vec<PathBuf> {
    files
        .iter()
        .map(|f| {
            let file = env.path(f);
            file.canonicalize().unwrap_or(file)
        })
        .collect()
}

/// The one the agent reads: the first with any text, else the last, its usual one.
fn marked_file(env: &Env, files: &[&str]) -> PathBuf {
    let mut all = marked_files(env, files);
    let usual = all.pop().expect("a file");
    all.into_iter()
        .find(|f| matches!(read_text(f), Ok(Some(_))))
        .unwrap_or(usual)
}

/// Where yap's line is in `text`, markers included.
fn marked_span(text: &str) -> Option<std::ops::Range<usize>> {
    let start = text.find(LINE_START)?;
    let end = start + text[start..].find(LINE_END)? + LINE_END.len();
    Some(start..end)
}

fn add_line(env: &Env, a: &Agent, skill: &str) -> Result<()> {
    match a.line {
        Line::Own { file, head } => write_file(&env.path(file), &own_line(head, skill)),
        Line::Marked { files } => mark_line(&marked_file(env, files), skill),
        Line::None => Ok(()),
    }
}

/// Add yap's line to the user's file, or bring it up to date.
fn mark_line(file: &Path, skill: &str) -> Result<()> {
    let marked = format!("{LINE_START}\n{}\n{LINE_END}", line(skill));
    let text = match read_text(file)? {
        None => format!("{marked}\n"),
        Some(mut t) => {
            if let Some(span) = marked_span(&t) {
                t.replace_range(span, &marked);
                t
            } else {
                format!("{}\n\n{marked}\n", t.trim_end_matches('\n'))
            }
        }
    };
    write_file(file, &text)
}

fn remove_line(env: &Env, a: &Agent) -> Result<()> {
    match a.line {
        Line::Own { file, .. } => remove_file(&env.path(file)),
        Line::Marked { files } => marked_files(env, files)
            .iter()
            .try_for_each(|f| unmark_line(f)),
        Line::None => Ok(()),
    }
}

fn unmark_line(file: &Path) -> Result<()> {
    let Some(mut text) = read_text(file)? else {
        return Ok(());
    };
    let Some(span) = marked_span(&text) else {
        return Ok(());
    };
    text.replace_range(span, "");
    if text.trim().is_empty() {
        return remove_file(file);
    }
    // At the end of the file, where yap put it, leave no gap behind.
    if text.ends_with("\n\n") {
        text.truncate(text.trim_end_matches('\n').len() + 1);
    }
    write_file(file, &text)
}

/// Agents connected by a version before 0.3.2 have no line: add it. The caller does this
/// once, so a user who deletes a line doesn't get it back.
pub fn add_missing_lines(env: &Env, skill: &str) -> Result<()> {
    for a in AGENTS {
        // An agent whose config can't be read is left alone, and doesn't stop the others.
        if connected(env, a).unwrap_or(false) {
            if let Line::Marked { files } = a.line {
                back_up(&marked_file(env, files))?;
            }
            add_line(env, a, skill)?;
        }
    }
    Ok(())
}

// ---- Claude Code ----------------------------------------------------------------------

fn claude_add(env: &Env) -> Result<()> {
    let Some(cli) = &env.claude_cli else {
        // No CLI (or a test home): write the user-scope entry ourselves.
        return edit_json(&env.path(".claude.json"), |v| {
            at_mut(v, &["mcpServers"]).insert(
                SERVER.into(),
                json!({ "type": "stdio", "command": env.command(), "args": ["mcp"], "env": {} }),
            );
        });
    };
    let _ = run(cli, &["mcp", "remove", "--scope", "user", SERVER]);
    let command = env.command();
    run(
        cli,
        &[
            "mcp", "add", "--scope", "user", SERVER, "--", &command, "mcp",
        ],
    )
}

fn claude_remove(env: &Env) -> Result<()> {
    match &env.claude_cli {
        Some(cli) => run(cli, &["mcp", "remove", "--scope", "user", SERVER]),
        None => edit_existing_json(&env.path(".claude.json"), |v| {
            remove_at(v, &["mcpServers"], |m| {
                m.shift_remove(SERVER);
            });
        }),
    }
}

fn run(cli: &Path, args: &[&str]) -> Result<()> {
    let out = std::process::Command::new(cli)
        .args(args)
        .output()
        .map_err(|e| Error::Agent(format!("couldn't run {}: {e}", cli.display())))?;
    if out.status.success() {
        Ok(())
    } else {
        let why = String::from_utf8_lossy(&out.stderr).trim().to_string();
        Err(Error::Agent(format!("claude {} failed: {why}", args[0])))
    }
}

// ---- Skills ---------------------------------------------------------------------------

fn skill_file(env: &Env, which: Skills) -> Option<PathBuf> {
    match which {
        Skills::Claude => Some(env.path(".claude/skills/yap/SKILL.md")),
        Skills::Shared => Some(env.path(".agents/skills/yap/SKILL.md")),
        Skills::None => None,
    }
}

fn skill_markdown(skill: &str) -> String {
    // Agents list every skill by its description, so it carries the skill's first line:
    // when to speak. A JSON string is a valid YAML one, quotes and colons included.
    let lead = json!(skill.lines().next().unwrap_or_default());
    format!("---\nname: yap\ndescription: {lead}\n---\n\n{skill}")
}

fn write_skill(env: &Env, which: Skills, skill: &str) -> Result<()> {
    match skill_file(env, which) {
        Some(file) => write_file(&file, &skill_markdown(skill)),
        None => Ok(()),
    }
}

fn remove_skill(env: &Env, which: Skills) -> Result<()> {
    let Some(file) = skill_file(env, which) else {
        return Ok(());
    };
    remove_file(&file)?;
    if let Some(dir) = file.parent() {
        // Only if empty: never delete anything the user put there.
        let _ = std::fs::remove_dir(dir);
    }
    Ok(())
}

// ---- Files ----------------------------------------------------------------------------

fn io(path: &Path, e: std::io::Error) -> Error {
    Error::Agent(format!("{}: {e}", path.display()))
}

/// Keep the user's original once, before yap's first change.
fn back_up(path: &Path) -> Result<()> {
    let mut backup = path.as_os_str().to_owned();
    backup.push(".yap-backup");
    let backup = PathBuf::from(backup);
    if path.exists() && !backup.exists() {
        std::fs::copy(path, &backup).map_err(|e| io(path, e))?;
    }
    Ok(())
}

fn write_file(path: &Path, text: &str) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| io(dir, e))?;
    }
    if std::fs::read_to_string(path).is_ok_and(|t| t == text) {
        return Ok(());
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".yap-tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, text).map_err(|e| io(path, e))?;
    std::fs::rename(&tmp, path).map_err(|e| io(path, e))
}

fn remove_file(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(io(path, e)),
        _ => Ok(()),
    }
}

fn read_text(path: &Path) -> Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(t) if t.trim().is_empty() => Ok(None),
        Ok(t) => Ok(Some(t)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io(path, e)),
    }
}

fn read_json(path: &Path) -> Result<Option<Value>> {
    read_text(path)?
        .map(|t| {
            serde_json::from_str(&t).map_err(|e| {
                Error::Agent(format!(
                    "yap can't read {} ({e}), so it left the file alone. Add yap there by hand.",
                    path.display()
                ))
            })
        })
        .transpose()
}

/// Change a JSON file. An object left empty is removed with the file: yap made it.
fn edit_json(path: &Path, change: impl FnOnce(&mut Value)) -> Result<()> {
    let mut v = read_json(path)?.unwrap_or_else(|| json!({}));
    if !v.is_object() {
        return Err(Error::Agent(format!(
            "{} isn't a JSON object, so yap left it alone",
            path.display()
        )));
    }
    let before = v.clone();
    change(&mut v);
    if v == before {
        return Ok(());
    }
    if v.as_object().is_some_and(Map::is_empty) {
        return remove_file(path);
    }
    let mut text = serde_json::to_string_pretty(&v).map_err(|e| Error::Agent(e.to_string()))?;
    text.push('\n');
    write_file(path, &text)
}

/// Take yap's part out of a JSON file. A missing file stays missing.
fn edit_existing_json(path: &Path, change: impl FnOnce(&mut Value)) -> Result<()> {
    if read_json(path)?.is_none() {
        return Ok(());
    }
    edit_json(path, change)
}

fn get_at<'a>(v: &'a Value, at: &[&str]) -> &'a Value {
    at.iter().fold(v, |v, k| &v[*k])
}

/// The object at `at`, made if missing.
fn at_mut<'a>(v: &'a mut Value, at: &[&str]) -> &'a mut Map<String, Value> {
    let mut cur = v;
    for k in at {
        let obj = cur.as_object_mut().expect("an object");
        let next = obj.entry(k.to_string()).or_insert_with(|| json!({}));
        if !next.is_object() {
            *next = json!({});
        }
        cur = next;
    }
    cur.as_object_mut().expect("an object")
}

/// The list at `at`, made if missing.
fn list_at<'a>(v: &'a mut Value, at: &[&str]) -> &'a mut Vec<Value> {
    let (last, parents) = at.split_last().expect("a path");
    let parent = at_mut(v, parents);
    let slot = parent.entry(last.to_string()).or_insert_with(|| json!([]));
    if !slot.is_array() {
        *slot = json!([]);
    }
    slot.as_array_mut().expect("an array")
}

/// Change the object at `at` if it exists, then drop any objects left empty on the way.
fn remove_at(v: &mut Value, at: &[&str], change: impl FnOnce(&mut Map<String, Value>)) {
    fn walk(v: &mut Value, at: &[&str], change: impl FnOnce(&mut Map<String, Value>)) {
        let Some(obj) = v.as_object_mut() else {
            return;
        };
        match at.split_first() {
            None => change(obj),
            Some((k, rest)) => {
                if let Some(child) = obj.get_mut(*k) {
                    walk(child, rest, change);
                    if child.as_object().is_some_and(Map::is_empty) {
                        obj.shift_remove(*k);
                    }
                }
            }
        }
    }
    walk(v, at, change);
}

fn read_toml(path: &Path) -> Result<Option<toml_edit::DocumentMut>> {
    read_text(path)?
        .map(|t| {
            t.parse::<toml_edit::DocumentMut>().map_err(|e| {
                Error::Agent(format!(
                    "yap can't read {} ({}), so it left the file alone",
                    path.display(),
                    e.message()
                ))
            })
        })
        .transpose()
}

/// Change a TOML file. A document left empty is removed with the file: yap made it.
fn edit_toml(path: &Path, change: impl FnOnce(&mut toml_edit::DocumentMut)) -> Result<()> {
    let mut doc = read_toml(path)?.unwrap_or_default();
    let before = doc.to_string();
    change(&mut doc);
    let after = doc.to_string();
    if after == before {
        return Ok(());
    }
    if after.trim().is_empty() {
        return remove_file(path);
    }
    write_file(path, &after)
}

fn edit_existing_toml(path: &Path, change: impl FnOnce(&mut toml_edit::DocumentMut)) -> Result<()> {
    if read_toml(path)?.is_none() {
        return Ok(());
    }
    edit_toml(path, change)
}

/// The table `key` in `t`, made (implicit, so no empty header is written) if missing.
fn table_in<'a>(t: &'a mut toml_edit::Table, key: &str) -> &'a mut toml_edit::Table {
    if !t.get(key).is_some_and(toml_edit::Item::is_table) {
        let mut new = toml_edit::Table::new();
        new.set_implicit(true);
        t.insert(key, toml_edit::Item::Table(new));
    }
    t[key].as_table_mut().expect("a table")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(home: &Path) -> Env {
        Env {
            home: home.to_path_buf(),
            command: PathBuf::from("/Applications/yap.app/Contents/MacOS/yap"),
            claude_cli: None,
            bin_dirs: vec![],
        }
    }

    fn read(home: &Path, f: &str) -> String {
        std::fs::read_to_string(home.join(f)).unwrap()
    }

    #[test]
    fn codex_round_trip_leaves_the_users_file_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let original =
            "# my settings\nmodel = \"gpt-5\"\n\n[mcp_servers.other]\ncommand = \"other\"\n";
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join(".codex/config.toml"), original).unwrap();
        let e = env(home);

        assert!(!list(&e).iter().find(|s| s.id == "codex").unwrap().connected);
        connect(&e, "codex", "# skill").unwrap();
        let text = read(home, ".codex/config.toml");
        let doc: toml::Table = toml::from_str(&text).unwrap();
        let yap = &doc["mcp_servers"]["yap"];
        assert_eq!(
            yap["command"].as_str(),
            Some("/Applications/yap.app/Contents/MacOS/yap")
        );
        assert_eq!(
            yap["tools"]["speak"]["approval_mode"].as_str(),
            Some("approve")
        );
        assert!(text.starts_with("# my settings\n"), "comments survive");
        assert!(list(&e).iter().find(|s| s.id == "codex").unwrap().connected);
        assert!(read(home, ".agents/skills/yap/SKILL.md").contains("# skill"));
        assert_eq!(read(home, ".codex/config.toml.yap-backup"), original);

        disconnect(&e, "codex").unwrap();
        assert_eq!(read(home, ".codex/config.toml"), original);
        assert!(!home.join(".agents/skills/yap").exists());
    }

    #[test]
    fn claude_code_without_the_cli_writes_its_files() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        let settings = "{\n  \"model\": \"opus\",\n  \"permissions\": {\n    \"allow\": [\n      \"Bash(ls:*)\"\n    ]\n  }\n}\n";
        std::fs::write(home.join(".claude/settings.json"), settings).unwrap();
        std::fs::write(home.join(".claude.json"), "{\n  \"numStartups\": 3\n}\n").unwrap();
        let e = env(home);

        connect(&e, "claude-code", "# skill").unwrap();
        let s: Value = serde_json::from_str(&read(home, ".claude/settings.json")).unwrap();
        assert_eq!(
            s["permissions"]["allow"],
            json!([
                "Bash(ls:*)",
                "mcp__yap__speak",
                "mcp__yap__unsay",
                "mcp__yap__voice_status"
            ])
        );
        let c: Value = serde_json::from_str(&read(home, ".claude.json")).unwrap();
        assert_eq!(c["mcpServers"]["yap"]["args"], json!(["mcp"]));
        assert!(home.join(".claude/skills/yap/SKILL.md").exists());
        // Connecting twice changes nothing.
        connect(&e, "claude-code", "# skill").unwrap();
        let s: Value = serde_json::from_str(&read(home, ".claude/settings.json")).unwrap();
        assert_eq!(s["permissions"]["allow"].as_array().unwrap().len(), 4);

        disconnect(&e, "claude-code").unwrap();
        assert_eq!(read(home, ".claude/settings.json"), settings);
        assert_eq!(read(home, ".claude.json"), "{\n  \"numStartups\": 3\n}\n");
        assert!(!home.join(".claude/skills/yap").exists());
    }

    #[test]
    fn json_agents_keep_other_servers_and_key_order() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".kiro/settings")).unwrap();
        let original = "{\n  \"mcpServers\": {\n    \"pencil\": {\n      \"command\": \"p\"\n    }\n  },\n  \"z\": 1,\n  \"a\": 2\n}\n";
        std::fs::write(home.join(".kiro/settings/mcp.json"), original).unwrap();
        let e = env(home);
        connect(&e, "kiro", "# skill").unwrap();
        let v: Value = serde_json::from_str(&read(home, ".kiro/settings/mcp.json")).unwrap();
        assert_eq!(
            v["mcpServers"]["yap"]["autoApprove"],
            json!(["speak", "unsay", "voice_status"])
        );
        assert_eq!(v["mcpServers"]["pencil"]["command"], "p");
        disconnect(&e, "kiro").unwrap();
        assert_eq!(read(home, ".kiro/settings/mcp.json"), original);
    }

    #[test]
    fn files_yap_created_are_gone_after_disconnecting() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        for id in [
            "codex",
            "grok",
            "cursor",
            "amp",
            "antigravity",
            "claude-code",
            "copilot",
            "kiro",
        ] {
            connect(&e, id, "# skill").unwrap();
            disconnect(&e, id).unwrap();
        }
        let left: Vec<_> = walk(dir.path());
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    fn walk(dir: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                out.extend(walk(&p));
            } else {
                out.push(p);
            }
        }
        out
    }

    #[test]
    fn the_shared_skill_stays_while_another_agent_uses_it() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        connect(&e, "codex", "# skill").unwrap();
        connect(&e, "amp", "# skill").unwrap();
        disconnect(&e, "amp").unwrap();
        assert!(dir.path().join(".agents/skills/yap/SKILL.md").exists());
        disconnect(&e, "codex").unwrap();
        assert!(!dir.path().join(".agents/skills/yap/SKILL.md").exists());
    }

    #[test]
    fn a_retired_agent_is_listed_only_until_it_is_turned_off() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        std::fs::create_dir_all(dir.path().join(".gemini")).unwrap();
        std::fs::write(dir.path().join(".gemini/settings.json"), "{\"a\": 1}\n").unwrap();
        let listed = || list(&e).iter().any(|s| s.id == "gemini");
        assert!(!listed());
        connect(&e, "gemini", "# skill").unwrap();
        assert!(listed());
        disconnect(&e, "gemini").unwrap();
        assert!(!listed());
    }

    #[test]
    fn gemini_gets_its_own_policy_file() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        connect(&e, "gemini", "# skill").unwrap();
        assert!(read(dir.path(), ".gemini/policies/yap.toml").contains("toolName = \"speak\""));
        disconnect(&e, "gemini").unwrap();
        assert!(!dir.path().join(".gemini/policies/yap.toml").exists());
    }

    #[test]
    fn an_unreadable_file_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        let broken = "{ // a comment\n \"mcpServers\": {} }";
        std::fs::write(home.join(".cursor/mcp.json"), broken).unwrap();
        let e = env(home);
        let err = connect(&e, "cursor", "# skill").unwrap_err();
        assert!(err.to_string().contains("left the file alone"));
        assert_eq!(read(home, ".cursor/mcp.json"), broken);
        let s = list(&e).into_iter().find(|s| s.id == "cursor").unwrap();
        assert!(s.installed && !s.connected && s.note.is_some());
    }

    #[test]
    fn codex_gets_one_line_in_its_instructions_and_loses_it_again() {
        for name in ["AGENTS.md", "AGENTS.override.md"] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let file = format!(".codex/{name}");
            std::fs::create_dir_all(home.join(".codex")).unwrap();
            let original = "# Mine\n\nBe brief.\n";
            std::fs::write(home.join(&file), original).unwrap();
            let e = env(home);

            connect(&e, "codex", "Speak when done.\nmore").unwrap();
            connect(&e, "codex", "Speak when done.\nmore").unwrap();
            let want = |line: &str| format!("{original}\n{LINE_START}\n{line}\n{LINE_END}\n");
            assert_eq!(read(home, &file), want("Speak when done."));
            refresh_skills(&e, "Sound is off.\nmore").unwrap();
            assert_eq!(read(home, &file), want("Sound is off."));

            // Text the user adds after it stays.
            std::fs::write(home.join(&file), want("x") + "\nLater.\n").unwrap();
            disconnect(&e, "codex").unwrap();
            let left = read(home, &file);
            assert!(left.starts_with(original) && left.ends_with("Later.\n"));
            assert!(!left.contains("yap"));

            std::fs::write(home.join(&file), original).unwrap();
            connect(&e, "codex", "Speak.").unwrap();
            disconnect(&e, "codex").unwrap();
            assert_eq!(read(home, &file), original);
        }
    }

    #[test]
    fn agents_with_a_rules_folder_get_their_own_file() {
        for (id, file) in [
            ("claude-code", ".claude/rules/yap.md"),
            ("antigravity", ".gemini/config/rules/yap.md"),
            ("copilot", ".copilot/instructions/yap.instructions.md"),
            ("kiro", ".kiro/steering/yap.md"),
            ("cursor", ".cursor/rules/yap.mdc"),
            ("grok", ".grok/rules/yap.md"),
            ("windsurf", ".devin/rules/yap.md"),
        ] {
            let dir = tempfile::tempdir().unwrap();
            let home = dir.path();
            let e = env(home);
            connect(&e, id, "Speak.\nmore").unwrap();
            assert!(read(home, file).ends_with("Speak.\n"), "{id}");
            refresh_skills(&e, "Sound is off.\nmore").unwrap();
            assert!(read(home, file).ends_with("Sound is off.\n"), "{id}");
            std::fs::remove_file(home.join(file)).unwrap();
            refresh_skills(&e, "Speak.").unwrap();
            assert!(!home.join(file).exists(), "{id}: deleted by the user");
            add_missing_lines(&e, "Speak.").unwrap();
            assert!(home.join(file).exists(), "{id}");
            disconnect(&e, id).unwrap();
            assert!(!home.join(file).exists(), "{id}");
        }
    }

    #[test]
    fn an_override_added_later_leaves_no_line_behind() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let e = env(home);
        connect(&e, "codex", "Speak.").unwrap();
        std::fs::write(home.join(".codex/AGENTS.override.md"), "Mine.\n").unwrap();
        connect(&e, "codex", "Speak.").unwrap();
        disconnect(&e, "codex").unwrap();
        assert_eq!(read(home, ".codex/AGENTS.override.md"), "Mine.\n");
        assert!(!home.join(".codex/AGENTS.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_instructions_file_stays_a_link() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        std::fs::create_dir_all(home.join(".codex")).unwrap();
        std::fs::write(home.join("dotfiles.md"), "Mine.\n").unwrap();
        let link = home.join(".codex/AGENTS.md");
        std::os::unix::fs::symlink(home.join("dotfiles.md"), &link).unwrap();
        connect(&env(home), "codex", "Speak.").unwrap();
        assert!(link.symlink_metadata().unwrap().is_symlink());
        assert!(read(home, "dotfiles.md").contains("Speak."));
    }

    #[test]
    fn a_line_the_user_deleted_stays_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let e = env(home);
        add_missing_lines(&e, "Speak.").unwrap();
        assert!(!home.join(".codex").exists(), "not connected, not touched");
        connect(&e, "codex", "Speak.").unwrap();
        std::fs::remove_file(home.join(".codex/AGENTS.md")).unwrap();
        refresh_skills(&e, "Speak more.").unwrap();
        assert!(!home.join(".codex/AGENTS.md").exists());
        add_missing_lines(&e, "Speak.").unwrap();
        assert!(read(home, ".codex/AGENTS.md").contains("Speak."));
    }

    #[test]
    fn the_skill_is_listed_by_when_to_speak() {
        let text = skill_markdown("Your \"voice\": speak.\n\n# More");
        assert!(text.contains("\ndescription: \"Your \\\"voice\\\": speak.\"\n---\n"));
    }

    #[test]
    fn skills_are_refreshed_where_they_exist() {
        let dir = tempfile::tempdir().unwrap();
        let e = env(dir.path());
        connect(&e, "codex", "# old").unwrap();
        refresh_skills(&e, "# new").unwrap();
        assert!(read(dir.path(), ".agents/skills/yap/SKILL.md").contains("# new"));
        assert!(!dir.path().join(".claude/skills/yap").exists());
    }
}
