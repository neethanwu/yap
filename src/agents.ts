/** Find the agents installed on this machine and wire yap into them as an MCP server. */
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { homedir } from "node:os";
import { dirname, join } from "node:path";
import { selfCommand } from "./paths";

const HOME = process.env.YAP_AGENT_HOME || homedir();
const APPDATA = process.env.APPDATA || join(HOME, "AppData", "Roaming");

export interface AgentStatus {
  id: string;
  name: string;
  installed: boolean;
  connected: boolean;
  configPath: string;
  note?: string;
}

function mcpCommand(): { command: string; args: string[] } {
  const [command = "yap", ...rest] = selfCommand();
  return { command, args: [...rest, "mcp"] };
}

function readJson(path: string): any {
  try {
    return JSON.parse(readFileSync(path, "utf8"));
  } catch {
    return {};
  }
}
function writeJson(path: string, data: any) {
  mkdirSync(dirname(path), { recursive: true });
  if (existsSync(path)) writeFileSync(`${path}.yap-backup`, readFileSync(path));
  writeFileSync(path, JSON.stringify(data, null, 2) + "\n");
}

/** Agents that keep MCP servers under a JSON key. */
interface JsonAgent {
  id: string;
  name: string;
  path: string;
  marker: string; // directory whose existence means "installed"
  key: string;
  entry: () => any;
}

const jsonAgents: JsonAgent[] = [
  {
    id: "cursor",
    name: "Cursor",
    path: join(HOME, ".cursor", "mcp.json"),
    marker: join(HOME, ".cursor"),
    key: "mcpServers",
    entry: () => mcpCommand(),
  },
  {
    id: "claude-desktop",
    name: "Claude Desktop",
    path:
      process.platform === "win32"
        ? join(APPDATA, "Claude", "claude_desktop_config.json")
        : join(HOME, "Library", "Application Support", "Claude", "claude_desktop_config.json"),
    marker:
      process.platform === "win32"
        ? join(APPDATA, "Claude")
        : join(HOME, "Library", "Application Support", "Claude"),
    key: "mcpServers",
    entry: () => mcpCommand(),
  },
  {
    id: "gemini",
    name: "Gemini CLI",
    path: join(HOME, ".gemini", "settings.json"),
    marker: join(HOME, ".gemini"),
    key: "mcpServers",
    entry: () => mcpCommand(),
  },
  {
    id: "windsurf",
    name: "Windsurf",
    path: join(HOME, ".codeium", "windsurf", "mcp_config.json"),
    marker: join(HOME, ".codeium", "windsurf"),
    key: "mcpServers",
    entry: () => mcpCommand(),
  },
  {
    id: "opencode",
    name: "OpenCode",
    path: join(HOME, ".config", "opencode", "opencode.json"),
    marker: join(HOME, ".config", "opencode"),
    key: "mcp",
    entry: () => {
      const { command, args } = mcpCommand();
      return { type: "local", command: [command, ...args], enabled: true };
    },
  },
];

// ---- Claude Code: use its own CLI so we never fight its config format ----
const CLAUDE_JSON = join(HOME, ".claude.json");
async function claudeCode(): Promise<AgentStatus> {
  const bin = Bun.which("claude");
  const cfg = readJson(CLAUDE_JSON);
  return {
    id: "claude-code",
    name: "Claude Code",
    installed: !!bin || existsSync(join(HOME, ".claude")),
    connected: !!cfg.mcpServers?.yap,
    configPath: CLAUDE_JSON,
  };
}

// ---- Codex: TOML, append/remove a self-contained block ----
const CODEX = join(HOME, ".codex", "config.toml");
const CODEX_RE = /\n?# yap:start[\s\S]*?# yap:end\n?/;
function codexStatus(): AgentStatus {
  const text = existsSync(CODEX) ? readFileSync(CODEX, "utf8") : "";
  return {
    id: "codex",
    name: "Codex",
    installed: !!Bun.which("codex") || existsSync(join(HOME, ".codex")),
    connected: /\[mcp_servers\.yap\]/.test(text),
    configPath: CODEX,
  };
}

export async function detectAgents(): Promise<AgentStatus[]> {
  const list: AgentStatus[] = [await claudeCode(), codexStatus()];
  for (const a of jsonAgents) {
    list.push({
      id: a.id,
      name: a.name,
      installed: existsSync(a.marker),
      connected: !!readJson(a.path)?.[a.key]?.yap,
      configPath: a.path,
    });
  }
  return list;
}

export async function connectAgent(id: string): Promise<string> {
  if (id === "claude-code") {
    const bin = Bun.which("claude");
    if (!bin) throw new Error("`claude` command not found");
    const { command, args } = mcpCommand();
    Bun.spawnSync([bin, "mcp", "remove", "--scope", "user", "yap"], { stdout: "ignore", stderr: "ignore" });
    const r = Bun.spawnSync([bin, "mcp", "add", "--scope", "user", "yap", "--", command, ...args]);
    if (r.exitCode !== 0) throw new Error(r.stderr.toString() || "claude mcp add failed");
    return "Connected. Restart Claude Code sessions to pick it up.";
  }
  if (id === "codex") {
    const text = existsSync(CODEX) ? readFileSync(CODEX, "utf8").replace(CODEX_RE, "\n") : "";
    const { command, args } = mcpCommand();
    const block = `\n# yap:start\n[mcp_servers.yap]\ncommand = ${JSON.stringify(command)}\nargs = ${JSON.stringify(args)}\n# yap:end\n`;
    mkdirSync(dirname(CODEX), { recursive: true });
    if (existsSync(CODEX)) writeFileSync(`${CODEX}.yap-backup`, readFileSync(CODEX));
    writeFileSync(CODEX, text.trimEnd() + "\n" + block);
    return "Connected. Restart Codex to pick it up.";
  }
  const a = jsonAgents.find((x) => x.id === id);
  if (!a) throw new Error(`unknown agent ${id}`);
  const cfg = readJson(a.path);
  cfg[a.key] = { ...(cfg[a.key] ?? {}), yap: a.entry() };
  writeJson(a.path, cfg);
  return `Connected. Restart ${a.name} to pick it up.`;
}

export async function disconnectAgent(id: string): Promise<string> {
  if (id === "claude-code") {
    const bin = Bun.which("claude");
    if (bin) Bun.spawnSync([bin, "mcp", "remove", "--scope", "user", "yap"]);
    return "Disconnected.";
  }
  if (id === "codex") {
    if (existsSync(CODEX)) writeFileSync(CODEX, readFileSync(CODEX, "utf8").replace(CODEX_RE, "\n"));
    return "Disconnected.";
  }
  const a = jsonAgents.find((x) => x.id === id);
  if (!a) throw new Error(`unknown agent ${id}`);
  const cfg = readJson(a.path);
  if (cfg[a.key]?.yap) {
    delete cfg[a.key].yap;
    writeJson(a.path, cfg);
  }
  return "Disconnected.";
}
