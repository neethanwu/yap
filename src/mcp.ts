/** stdio MCP server: what agents see. Three tools: speak, show, stop. */
import { McpServer } from "@modelcontextprotocol/sdk/server/mcp.js";
import { StdioServerTransport } from "@modelcontextprotocol/sdk/server/stdio.js";
import { z } from "zod";
import { api, ensureDaemon } from "./client";
import { loadConfig } from "./config";
import { VERSION } from "./paths";
import { SHOW_DESCRIPTION, SPEAK_DESCRIPTION, speakingGuide } from "./prompt";

export async function runMcp() {
  ensureDaemon().catch(() => {}); // warm it up; tools retry on demand
  const server = new McpServer({ name: "yap", version: VERSION }, { instructions: speakingGuide(loadConfig()) });
  const agentName = () => server.server.getClientVersion()?.name ?? "agent";
  const text = (t: string) => ({ content: [{ type: "text" as const, text: t }] });
  const fail = (e: any) => ({ ...text(`yap error: ${e?.message ?? e}`), isError: true });

  server.registerTool(
    "speak",
    {
      title: "Speak out loud",
      description: SPEAK_DESCRIPTION,
      inputSchema: {
        text: z.string().min(1).describe("What to say, written for the ear. Short. No markdown, code, paths or URLs."),
        instructions: z
          .string()
          .optional()
          .describe("Optional delivery direction, e.g. 'calm', 'excited', 'apologetic'. Honored by voices that support it."),
        wait: z.boolean().optional().describe("Block until finished speaking. Default false."),
        interrupt: z.boolean().optional().describe("Cut off anything currently playing first. Default false."),
      },
    },
    async ({ text: t, instructions, wait, interrupt }) => {
      try {
        const r = await api("/api/say", { text: t, instructions, wait, interrupt, agent: agentName() });
        if (r.skipped) return text("Not spoken: the user has muted yap. Write your answer as text instead.");
        if (r.state === "error") return fail(r.error);
        if (wait) return text(`Spoken (${r.state}).`);
        return text(r.queuePosition > 1 ? `Queued (position ${r.queuePosition}).` : "Speaking now.");
      } catch (e) {
        return fail(e);
      }
    },
  );

  server.registerTool(
    "show",
    {
      title: "Show on screen",
      description: SHOW_DESCRIPTION,
      inputSchema: {
        target: z.string().describe("Absolute path of a local file, or an http(s) URL."),
        highlight: z.string().optional().describe("Exact short quote from the document to scroll to and highlight."),
      },
    },
    async ({ target, highlight }) => {
      try {
        const r = await api("/api/show", { target, highlight });
        return text(`Opened ${r.opened} in ${r.how}.${highlight ? " Highlighted the passage." : ""}`);
      } catch (e) {
        return fail(e);
      }
    },
  );

  server.registerTool(
    "stop_speaking",
    { title: "Stop speaking", description: "Immediately stop any speech that is playing or queued.", inputSchema: {} },
    async () => {
      try {
        await api("/api/stop", {});
        return text("Stopped.");
      } catch (e) {
        return fail(e);
      }
    },
  );

  await server.connect(new StdioServerTransport());
}
