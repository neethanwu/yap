/**
 * The yap daemon: a tiny localhost server that owns the speaker queue, the settings page
 * and the "stage" (a viewer the agent can put documents on while it talks).
 * MCP servers and the CLI are thin clients of this.
 */
import { existsSync, readFileSync, statSync } from "node:fs";
import { basename, extname, resolve } from "node:path";
import { marked } from "marked";
import { detectAgents, connectAgent, disconnectAgent } from "./agents";
import { applyPatch, loadConfig, redact, saveConfig, type Config, type ProviderId } from "./config";
import { BASE_URL, HOST, PORT, VERSION } from "./paths";
import { openInBrowser } from "./open";
import { speakingGuide } from "./prompt";
import { listModels, listVoices } from "./providers";
import { Speaker } from "./speaker";
// Embedded at compile time so the binary is self-contained.
import indexHtmlRaw from "../web/index.html" with { type: "text" };
import stageHtmlRaw from "../web/stage.html" with { type: "text" };
const indexHtml = indexHtmlRaw as unknown as string;
const stageHtml = stageHtmlRaw as unknown as string;

let config: Config = loadConfig();
const speaker = new Speaker(() => config);

// Documents the agent has shown. The stage can only read files that were explicitly shown.
const docs = new Map<string, { path: string; at: number }>();
const clients = new Set<{ send: (ev: string, data: unknown) => void; stage: boolean }>();

function broadcast(ev: string, data: unknown) {
  for (const c of clients) c.send(ev, data);
}
speaker.on(broadcast);


const json = (data: unknown, status = 200) =>
  new Response(JSON.stringify(data), { status, headers: { "content-type": "application/json" } });
const bad = (msg: string, status = 400) => json({ error: msg }, status);

const MD = new Set([".md", ".markdown", ".mdx", ".txt"]);

function show(target: string, highlight?: string): { opened: string; how: string } {
  target = target.trim();
  if (/^https?:\/\//i.test(target)) {
    const url = highlight ? `${target.split("#")[0]}#:~:text=${encodeURIComponent(highlight)}` : target;
    openInBrowser(url);
    return { opened: url, how: "browser" };
  }
  const path = resolve(target.replace(/^file:\/\//, "").replace(/^~(?=\/)/, process.env.HOME || "~"));
  if (!existsSync(path) || !statSync(path).isFile()) throw new Error(`No such file: ${path}`);
  if (MD.has(extname(path).toLowerCase())) {
    const id = Bun.hash(path).toString(36);
    docs.set(id, { path, at: Date.now() });
    const stages = [...clients].filter((c) => c.stage);
    if (stages.length) {
      for (const c of stages) c.send("show", { doc: id, highlight });
      return { opened: path, how: "yap stage (already open)" };
    }
    const q = new URLSearchParams({ doc: id, ...(highlight ? { hl: highlight } : {}) });
    openInBrowser(`${BASE_URL}/stage?${q}`);
    return { opened: path, how: "yap stage" };
  }
  openInBrowser(path);
  return { opened: path, how: "default app" };
}

function guard(req: Request): string | null {
  const url = new URL(req.url);
  // Block DNS-rebinding and cross-site requests: only our own origin may drive the daemon.
  const host = req.headers.get("host") || "";
  if (host !== `${HOST}:${PORT}` && host !== `localhost:${PORT}`) return "bad host";
  const origin = req.headers.get("origin");
  if (origin && origin !== `http://${HOST}:${PORT}` && origin !== `http://localhost:${PORT}`) return "bad origin";
  if (req.method === "POST" && !(req.headers.get("content-type") || "").includes("application/json"))
    return "json only";
  void url;
  return null;
}

async function body(req: Request): Promise<any> {
  try {
    return await req.json();
  } catch {
    return {};
  }
}

export function startDaemon() {
  const server = Bun.serve({
    hostname: HOST,
    port: PORT,
    idleTimeout: 0,
    async fetch(req) {
      const blocked = guard(req);
      if (blocked) return bad(blocked, 403);
      const url = new URL(req.url);
      const p = url.pathname;
      const q = url.searchParams;
      try {
        if (p === "/" || p === "/index.html")
          return new Response(indexHtml, { headers: { "content-type": "text/html; charset=utf-8" } });
        if (p === "/stage")
          return new Response(stageHtml, { headers: { "content-type": "text/html; charset=utf-8" } });

        if (p === "/api/health") return json({ ok: true, version: VERSION, pid: process.pid });

        if (p === "/api/config" && req.method === "GET") return json(redact(config));
        if (p === "/api/config" && req.method === "POST") {
          config = applyPatch(config, await body(req));
          saveConfig(config);
          broadcast("config", redact(config));
          return json(redact(config));
        }

        if (p === "/api/guide") return new Response(speakingGuide(config));

        if (p === "/api/models") return json(await listModels(q.get("provider") as ProviderId));
        if (p === "/api/voices")
          return json(
            await listVoices(config, q.get("provider") as ProviderId, q.get("model") || undefined, q.get("q") || undefined),
          );

        if (p === "/api/say" && req.method === "POST") {
          const b = await body(req);
          if (!b.text || typeof b.text !== "string") return bad("text is required");
          if (!config.enabled && !b.force) return json({ skipped: true, reason: "yap is muted" });
          const u = speaker.say(b.text, { instructions: b.instructions, agent: b.agent, interrupt: b.interrupt });
          if (b.wait) return json(await speaker.waitFor(u.id));
          return json({ ...u, queuePosition: speaker.queue.indexOf(u) + 1 });
        }
        if (p === "/api/stop" && req.method === "POST") {
          speaker.stop();
          return json({ ok: true });
        }
        if (p === "/api/show" && req.method === "POST") {
          const b = await body(req);
          if (!b.target) return bad("target is required");
          return json(show(String(b.target), b.highlight ? String(b.highlight) : undefined));
        }
        if (p === "/api/doc") {
          const d = docs.get(q.get("id") || "");
          if (!d) return bad("unknown document", 404);
          const src = readFileSync(d.path, "utf8");
          const html = extname(d.path) === ".txt" ? `<pre>${Bun.escapeHTML(src)}</pre>` : await marked.parse(src);
          return json({ title: basename(d.path), path: d.path, html });
        }
        if (p === "/api/history") return json({ current: speaker.current, queue: speaker.queue, history: speaker.history });

        if (p === "/api/agents" && req.method === "GET") return json(await detectAgents());
        if (p === "/api/agents" && req.method === "POST") {
          const b = await body(req);
          const r = b.disconnect ? await disconnectAgent(b.id) : await connectAgent(b.id);
          return json({ result: r, agents: await detectAgents() });
        }

        if (p === "/api/events") {
          const stage = q.get("stage") === "1";
          let client: { send: (ev: string, data: unknown) => void; stage: boolean };
          let ping: ReturnType<typeof setInterval>;
          const stream = new ReadableStream({
            start(ctrl) {
              const enc = new TextEncoder();
              client = {
                stage,
                send: (ev, data) => {
                  try {
                    ctrl.enqueue(enc.encode(`event: ${ev}\ndata: ${JSON.stringify(data)}\n\n`));
                  } catch {}
                },
              };
              clients.add(client);
              client.send("hello", { version: VERSION, current: speaker.current });
              ping = setInterval(() => client.send("ping", Date.now()), 15000);
            },
            cancel() {
              clearInterval(ping);
              clients.delete(client);
            },
          });
          return new Response(stream, {
            headers: { "content-type": "text/event-stream", "cache-control": "no-cache", connection: "keep-alive" },
          });
        }
        return bad("not found", 404);
      } catch (e: any) {
        return bad(e?.message ?? String(e), 500);
      }
    },
  });
  console.log(`yap ${VERSION} listening on ${BASE_URL}`);
  return server;
}
