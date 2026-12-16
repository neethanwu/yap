#!/usr/bin/env bun
import { connectAgent, detectAgents } from "./agents";
import { api, ensureDaemon } from "./client";
import { loadConfig } from "./config";
import { BASE_URL, VERSION } from "./paths";
import { speakingGuide } from "./prompt";

const HELP = `yap ${VERSION} — give your AI agent a voice

  yap                 open the settings page
  yap setup           connect yap to the agents on this machine, then open settings
  yap say "text"      say something (also reads stdin)
  yap show <file|url> [--highlight "quote"]
  yap stop            stop talking
  yap mcp             run the MCP server (agents start this for you)
  yap serve           run the daemon in the foreground
  yap guide           print the speaking instructions agents receive
  yap version
`;

function flag(args: string[], name: string): string | undefined {
  const i = args.indexOf(name);
  if (i < 0) return undefined;
  const v = args[i + 1];
  args.splice(i, 2);
  return v;
}

async function main() {
  const [cmd = "open", ...args] = process.argv.slice(2);
  switch (cmd) {
    case "serve": {
      const { startDaemon } = await import("./daemon");
      startDaemon();
      return;
    }
    case "mcp": {
      const { runMcp } = await import("./mcp");
      await runMcp();
      return;
    }
    case "say": {
      const instructions = flag(args, "--style");
      const wait = args.includes("--wait");
      let text = args.filter((a) => a !== "--wait").join(" ");
      if (!text && !process.stdin.isTTY) text = await new Response(Bun.stdin.stream()).text();
      if (!text.trim()) throw new Error('usage: yap say "text"');
      const r = await api("/api/say", { text, instructions, wait: wait || undefined, agent: "cli" });
      if (r.state === "error") throw new Error(r.error);
      if (r.skipped) console.log("yap is muted");
      return;
    }
    case "show": {
      const highlight = flag(args, "--highlight");
      const r = await api("/api/show", { target: args[0], highlight });
      console.log(`opened ${r.opened} (${r.how})`);
      return;
    }
    case "stop":
      await api("/api/stop", {});
      return;
    case "guide":
      console.log(speakingGuide(loadConfig()));
      return;
    case "setup": {
      await ensureDaemon();
      const agents = await detectAgents();
      for (const a of agents.filter((x) => x.installed && !x.connected)) {
        try {
          console.log(`✓ ${a.name}: ${await connectAgent(a.id)}`);
        } catch (e: any) {
          console.log(`✗ ${a.name}: ${e.message}`);
        }
      }
      for (const a of agents.filter((x) => x.connected)) console.log(`✓ ${a.name}: already connected`);
      if (!agents.some((x) => x.installed)) console.log("No supported agents found. You can connect them later from the settings page.");
      if (!process.argv.includes("--no-open") && !process.env.YAP_NO_OPEN) {
        const { openInBrowser } = await import("./open");
        openInBrowser(BASE_URL);
        console.log(`\nSettings: ${BASE_URL}`);
      }
      return;
    }
    case "open": {
      await ensureDaemon();
      const { openInBrowser } = await import("./open");
      openInBrowser(BASE_URL);
      console.log(BASE_URL);
      return;
    }
    case "version":
    case "--version":
    case "-v":
      console.log(VERSION);
      return;
    default:
      console.log(HELP);
  }
}

main().catch((e) => {
  console.error(`yap: ${e?.message ?? e}`);
  process.exit(1);
});
