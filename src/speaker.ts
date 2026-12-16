/**
 * One mouth for the whole machine. Every agent session funnels into this queue,
 * so two Claude Code windows never talk over each other.
 *
 * Latency trick: the first sentence is synthesized alone and starts playing while
 * the rest is being synthesized ("speak the first breath early").
 */
import { appendFileSync, readFileSync } from "node:fs";
import type { Config } from "./config";
import { HISTORY_PATH } from "./paths";
import { needsWav, playAudio, runCommand, type Playing } from "./player";
import { synthesize, systemSpeakCommand, systemVoices, type Audio, type VoiceInfo } from "./providers";

export interface Utterance {
  id: string;
  text: string;
  instructions?: string;
  agent?: string;
  at: number;
  state: "queued" | "speaking" | "done" | "error" | "stopped";
  error?: string;
  latencyMs?: number;
}

type Listener = (event: string, data: unknown) => void;

/** Split into speakable chunks: a short first chunk, then ~220-char groups on sentence ends. */
export function chunkText(text: string): string[] {
  const sentences = text
    .replace(/\s+/g, " ")
    .trim()
    .match(/[^。！？!?.;；\n]+[。！？!?.;；]*["”』」)]*\s*/g) ?? [text];
  const chunks: string[] = [];
  let cur = "";
  const firstMin = /[\u3400-\u9fff]/.test(text) ? 8 : 24;
  for (const s of sentences) {
    // The first chunk goes out as soon as it is a real sentence, so audio starts early;
    // later chunks are larger for natural prosody.
    const full = chunks.length === 0 ? cur.length >= firstMin : (cur + s).length > 220;
    if (cur && full) {
      chunks.push(cur.trim());
      cur = "";
    }
    cur += s;
  }
  if (cur.trim()) chunks.push(cur.trim());
  return chunks.filter(Boolean);
}

export class Speaker {
  queue: Utterance[] = [];
  history: Utterance[] = [];
  current: Utterance | null = null;
  private playing: Playing | null = null;
  private abort: AbortController | null = null;
  private running = false;
  private listeners = new Set<Listener>();

  constructor(private getConfig: () => Config) {
    // Restore recent history so the settings page survives a daemon restart.
    try {
      const lines = readFileSync(HISTORY_PATH, "utf8").trim().split("\n").slice(-200);
      this.history = lines.map((l) => JSON.parse(l) as Utterance).reverse();
    } catch {}
  }

  on(l: Listener) {
    this.listeners.add(l);
    return () => this.listeners.delete(l);
  }
  private emit(event: string, data: unknown) {
    for (const l of this.listeners) l(event, data);
  }

  say(text: string, opts: { instructions?: string; agent?: string; interrupt?: boolean } = {}): Utterance {
    const u: Utterance = {
      id: Math.random().toString(36).slice(2, 10),
      text: text.trim(),
      instructions: opts.instructions,
      agent: opts.agent,
      at: Date.now(),
      state: "queued",
    };
    if (opts.interrupt) this.stop();
    this.queue.push(u);
    this.emit("queued", u);
    void this.pump();
    return u;
  }

  /** Resolves when the utterance has finished (or failed). */
  waitFor(id: string): Promise<Utterance> {
    return new Promise((resolve) => {
      const find = () => this.history.find((h) => h.id === id);
      const hit = find();
      if (hit) return resolve(hit);
      const off = this.on((ev, d: any) => {
        if ((ev === "done" || ev === "error" || ev === "stopped") && d.id === id) {
          off();
          resolve(d);
        }
      });
    });
  }

  stop() {
    const dropped = this.queue.splice(0);
    for (const u of dropped) this.finish(u, "stopped");
    this.abort?.abort();
    this.playing?.stop();
  }

  private finish(u: Utterance, state: Utterance["state"], error?: string) {
    if (u.state === "done" || u.state === "error" || u.state === "stopped") return;
    u.state = state;
    if (error) u.error = error;
    this.history.unshift(u);
    this.history.length = Math.min(this.history.length, 200);
    try {
      appendFileSync(HISTORY_PATH, JSON.stringify(u) + "\n");
    } catch {}
    this.emit(state, u);
  }

  private async pump() {
    if (this.running) return;
    this.running = true;
    try {
      while (this.queue.length) {
        const u = this.queue.shift()!;
        this.current = u;
        u.state = "speaking";
        this.emit("speaking", u);
        try {
          await this.speakOne(u);
          this.finish(u, this.abort?.signal.aborted ? "stopped" : "done");
        } catch (e: any) {
          if (this.abort?.signal.aborted) this.finish(u, "stopped");
          else this.finish(u, "error", e?.message ?? String(e));
        }
        this.current = null;
      }
    } finally {
      this.running = false;
    }
  }

  private async speakOne(u: Utterance) {
    const cfg = this.getConfig();
    this.abort = new AbortController();
    const signal = this.abort.signal;
    const t0 = Date.now();

    if (cfg.provider === "system") {
      const cmd = systemSpeakCommand(u.text, await systemVoiceFor(u.text, cfg.providers.system.voice), cfg.speed);
      if (!cmd) throw new Error("No system voice on this OS. Pick a cloud voice in yap settings.");
      u.latencyMs = 0;
      this.playing = runCommand(cmd);
      await this.playing.done;
      return;
    }

    const chunks = chunkText(u.text);
    // Kick off synthesis for every chunk right away (bounded by chunk count, usually 1-3),
    // then play them in order as each arrives.
    const pending: Promise<Audio>[] = chunks.map((c) =>
      synthesize(cfg, c, { instructions: u.instructions, signal }).then((a) =>
        a.format === "mp3" && needsWav() ? Promise.reject(new Error("mp3 playback needs ffplay or mpv")) : a,
      ),
    );
    pending.forEach((p) => p.catch(() => {})); // avoid unhandled rejections for later chunks
    for (let i = 0; i < pending.length; i++) {
      if (signal.aborted) return;
      const audio = (await pending[i])!;
      if (i === 0) u.latencyMs = Date.now() - t0;
      if (signal.aborted) return;
      this.playing = playAudio(audio, cfg.volume);
      await this.playing.done;
    }
  }
}

let voiceCache: VoiceInfo[] | null = null;
/** OS voices are monolingual: if the agent speaks Chinese to an English voice, switch to a Chinese one. */
async function systemVoiceFor(text: string, chosen?: string): Promise<string | undefined> {
  if (process.platform !== "darwin") return chosen;
  const cjk = /[\u3400-\u9fff]/.test(text);
  voiceCache ??= await systemVoices().catch(() => []);
  const locale = voiceCache.find((v) => v.id === chosen)?.description ?? "";
  if (cjk && !locale.startsWith("zh")) {
    const zh = voiceCache.filter((v) => v.description?.startsWith("zh-CN"));
    return (zh.find((v) => /Tingting|Lilian|Yu-shu/.test(v.id)) ?? zh[0])?.id ?? chosen;
  }
  if (!cjk && locale.startsWith("zh")) return undefined; // fall back to the system default voice
  return chosen;
}
