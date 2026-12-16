/**
 * Voice providers. Each turns text into audio bytes (or, for the OS voice, speaks directly).
 *
 * OpenRouter is the recommended default: one key reaches ElevenLabs, Fish Audio, Gemini,
 * MiniMax, Qwen, Kokoro and ~50 other speech models through one OpenAI-compatible endpoint,
 * and its public catalog tells us which voices / formats each model supports.
 */
import type { Config, ProviderConfig, ProviderId } from "./config";

export type AudioFormat = "mp3" | "wav" | "pcm";
export interface Audio {
  bytes: Uint8Array;
  format: AudioFormat;
  sampleRate?: number;
}
export interface SynthOptions {
  instructions?: string;
  speed?: number;
  signal?: AbortSignal;
}

export interface ModelInfo {
  id: string;
  name: string;
  voices: string[] | null; // null = free-form voice id
  formats: AudioFormat[];
  speed?: { min: number; max: number };
  instructions: boolean;
  pricePerMChars?: number;
  free?: boolean;
  description?: string;
}
export interface VoiceInfo {
  id: string;
  name: string;
  description?: string;
  preview?: string;
}

class ProviderError extends Error {}

async function check(res: Response, who: string): Promise<Response> {
  if (res.ok) return res;
  let detail = await res.text().catch(() => "");
  try {
    const j = JSON.parse(detail);
    detail = j.error?.message || j.detail?.message || j.message || j.detail || detail;
  } catch {}
  const hint =
    res.status === 401 ? " (check the API key)" : res.status === 402 ? " (out of credits)" : "";
  throw new ProviderError(`${who} ${res.status}: ${String(detail).slice(0, 300)}${hint}`);
}

// ---------- OpenRouter ----------

const OR = "https://openrouter.ai/api/v1";
let orCatalog: { at: number; models: ModelInfo[] } | null = null;

export async function openrouterModels(): Promise<ModelInfo[]> {
  if (orCatalog && Date.now() - orCatalog.at < 30 * 60_000) return orCatalog.models;
  const [cat, list] = await Promise.all([
    fetch(`${OR}/audio/speech/models`).then((r) => check(r, "OpenRouter")).then((r) => r.json()),
    fetch(`${OR}/models?output_modalities=speech`)
      .then((r) => r.json())
      .catch(() => ({ data: [] })),
  ]);
  const prices = new Map<string, number>();
  const freeIds = new Set<string>();
  for (const m of (list as any).data ?? []) {
    prices.set(m.id, Number(m.pricing?.prompt ?? NaN) * 1e6);
    if (Number(m.pricing?.prompt) === 0 && Number(m.pricing?.completion) === 0) freeIds.add(m.id);
  }
  const ids = new Set<string>();
  const models: ModelInfo[] = [];
  const add = (id: string, m: any) => {
    if (ids.has(id)) return;
    ids.add(id);
    const p = m.output_modalities?.[0]?.supported_parameters ?? {};
    const voices = p.voice?.type === "enum" ? (p.voice.values as string[]) : null;
    const formats = ((p.response_format?.values as string[]) ?? ["mp3"]).filter((f) =>
      ["mp3", "wav", "pcm"].includes(f),
    ) as AudioFormat[];
    models.push({
      id,
      name: m.name ?? id,
      voices,
      formats,
      speed: p.speed?.type === "range" ? { min: p.speed.min, max: p.speed.max } : undefined,
      instructions: !!p.instructions,
      pricePerMChars: prices.get(id),
      free: id.endsWith(":free") || freeIds.has(id),
      description: m.description,
    });
  };
  for (const m of (cat as any).data ?? []) add(m.id, m);
  // Free variants appear in the general list but not the speech catalog; inherit params.
  for (const id of prices.keys()) {
    if (!ids.has(id) && id.endsWith(":free")) {
      const base = (cat as any).data?.find((m: any) => id.startsWith(m.id.replace(/-\d{8}$/, "")));
      add(id, base ?? { name: id });
    }
  }
  orCatalog = { at: Date.now(), models };
  return models;
}

function pickFormat(formats: AudioFormat[]): AudioFormat {
  for (const f of ["mp3", "wav", "pcm"] as AudioFormat[]) if (formats.includes(f)) return f;
  return "mp3";
}

async function openaiStyle(
  base: string,
  key: string | undefined,
  body: Record<string, unknown>,
  format: AudioFormat,
  who: string,
  signal?: AbortSignal,
): Promise<Audio> {
  const res = await fetch(`${base.replace(/\/$/, "")}/audio/speech`, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(key ? { Authorization: `Bearer ${key}` } : {}),
      "HTTP-Referer": "https://github.com/yap-voice/yap",
      "X-Title": "yap",
    },
    body: JSON.stringify({ ...body, response_format: format }),
    signal,
  });
  await check(res, who);
  const ct = res.headers.get("content-type") || "";
  const bytes = new Uint8Array(await res.arrayBuffer());
  const real: AudioFormat = ct.includes("mpeg") ? "mp3" : ct.includes("wav") ? "wav" : ct.includes("pcm") ? "pcm" : format;
  return { bytes, format: real, sampleRate: 24000 };
}

async function synthOpenRouter(p: ProviderConfig, text: string, o: SynthOptions, cfg: Config): Promise<Audio> {
  if (!p.apiKey) throw new ProviderError("OpenRouter API key is not set. Open the yap settings page to add one.");
  const model = p.model || "elevenlabs/eleven-flash-v2.5";
  const info = (await openrouterModels().catch(() => [])).find((m) => m.id === model);
  const body: Record<string, unknown> = { model, input: text };
  if (p.voice) body.voice = p.voice;
  if (o.instructions && (info?.instructions ?? false)) body.instructions = o.instructions;
  const speed = o.speed ?? cfg.speed;
  if (info?.speed && speed !== 1) body.speed = Math.min(info.speed.max, Math.max(info.speed.min, speed));
  return openaiStyle(OR, p.apiKey, body, pickFormat(info?.formats ?? ["mp3"]), "OpenRouter", o.signal);
}

// ---------- OpenAI-compatible (OpenAI, local Kokoro-FastAPI, LM Studio, etc.) ----------

async function synthOpenAI(p: ProviderConfig, text: string, o: SynthOptions, cfg: Config): Promise<Audio> {
  const body: Record<string, unknown> = { model: p.model || "gpt-4o-mini-tts", input: text, voice: p.voice || "alloy" };
  if (o.instructions) body.instructions = o.instructions;
  const speed = o.speed ?? cfg.speed;
  if (speed !== 1) body.speed = speed;
  return openaiStyle(p.baseUrl || "https://api.openai.com/v1", p.apiKey, body, "mp3", "Speech endpoint", o.signal);
}

// ---------- ElevenLabs (direct: your own cloned / library voices) ----------

const EL = "https://api.elevenlabs.io";
export const ELEVEN_MODELS: ModelInfo[] = [
  { id: "eleven_flash_v2_5", name: "Flash v2.5 · fastest", voices: null, formats: ["mp3"], instructions: false },
  { id: "eleven_turbo_v2_5", name: "Turbo v2.5", voices: null, formats: ["mp3"], instructions: false },
  { id: "eleven_multilingual_v2", name: "Multilingual v2", voices: null, formats: ["mp3"], instructions: false },
  { id: "eleven_v3", name: "v3 · most expressive", voices: null, formats: ["mp3"], instructions: false },
];

async function synthEleven(p: ProviderConfig, text: string, o: SynthOptions, cfg: Config): Promise<Audio> {
  if (!p.apiKey) throw new ProviderError("ElevenLabs API key is not set.");
  if (!p.voice) throw new ProviderError("Pick an ElevenLabs voice in yap settings.");
  const speed = Math.min(1.2, Math.max(0.7, o.speed ?? cfg.speed));
  const res = await fetch(
    `${EL}/v1/text-to-speech/${encodeURIComponent(p.voice)}?output_format=mp3_44100_128`,
    {
      method: "POST",
      headers: { "xi-api-key": p.apiKey, "Content-Type": "application/json" },
      body: JSON.stringify({ text, model_id: p.model || "eleven_flash_v2_5", voice_settings: { speed } }),
      signal: o.signal,
    },
  );
  await check(res, "ElevenLabs");
  return { bytes: new Uint8Array(await res.arrayBuffer()), format: "mp3" };
}

export async function elevenVoices(p: ProviderConfig): Promise<VoiceInfo[]> {
  if (!p.apiKey) return [];
  const res = await check(
    await fetch(`${EL}/v2/voices?page_size=100`, { headers: { "xi-api-key": p.apiKey } }),
    "ElevenLabs",
  );
  const j: any = await res.json();
  return (j.voices ?? []).map((v: any) => ({
    id: v.voice_id,
    name: v.name,
    description: [v.labels?.accent, v.labels?.gender, v.labels?.descriptive ?? v.labels?.description]
      .filter(Boolean)
      .join(" · "),
    preview: v.preview_url,
  }));
}

// ---------- Fish Audio (direct: huge community voice library, great Chinese) ----------

const FISH = "https://api.fish.audio";
export const FISH_MODELS: ModelInfo[] = [
  { id: "s3-pro", name: "S3 Pro", voices: null, formats: ["mp3"], instructions: true },
  { id: "s3-pro-free", name: "S3 Pro · free tier", voices: null, formats: ["mp3"], instructions: true, free: true },
  { id: "s2.1-pro", name: "S2.1 Pro", voices: null, formats: ["mp3"], instructions: true },
  { id: "drama-3", name: "Drama 3 · expressive", voices: null, formats: ["mp3"], instructions: true },
];

async function synthFish(p: ProviderConfig, text: string, o: SynthOptions, cfg: Config): Promise<Audio> {
  if (!p.apiKey) throw new ProviderError("Fish Audio API key is not set.");
  const body: Record<string, unknown> = {
    text: o.instructions ? `[${o.instructions}] ${text}` : text,
    format: "mp3",
    mp3_bitrate: 128,
    latency: p.model === "s3-pro-free" ? "normal" : "low",
    prosody: { speed: o.speed ?? cfg.speed },
  };
  if (p.voice) body.reference_id = p.voice;
  const res = await fetch(`${FISH}/v1/tts`, {
    method: "POST",
    headers: { Authorization: `Bearer ${p.apiKey}`, "Content-Type": "application/json", model: p.model || "s3-pro" },
    body: JSON.stringify(body),
    signal: o.signal,
  });
  await check(res, "Fish Audio");
  return { bytes: new Uint8Array(await res.arrayBuffer()), format: "mp3" };
}

export async function fishVoices(p: ProviderConfig, query = ""): Promise<VoiceInfo[]> {
  if (!p.apiKey) return [];
  const get = async (qs: string) => {
    const res = await check(
      await fetch(`${FISH}/model?${qs}`, { headers: { Authorization: `Bearer ${p.apiKey}` } }),
      "Fish Audio",
    );
    const j: any = await res.json();
    return (j.items ?? []).map((v: any) => ({
      id: v._id,
      name: v.title,
      description: [(v.languages ?? []).join("/"), v.author?.nickname].filter(Boolean).join(" · "),
      preview: v.samples?.[0]?.audio,
    })) as VoiceInfo[];
  };
  if (query) return get(`page_size=30&title=${encodeURIComponent(query)}&sort_by=score`);
  const [mine, popular] = await Promise.all([
    get("page_size=30&self=true").catch(() => []),
    get("page_size=30&sort_by=task_count"),
  ]);
  return [...mine.map((v) => ({ ...v, description: `yours · ${v.description}` })), ...popular];
}

// ---------- OS voice (zero setup, offline) ----------

// macOS ships joke voices; nobody wants their agent to report a failing build as "Bad News".
const NOVELTY = new Set(["Albert", "Bad News", "Bahh", "Bells", "Boing", "Bubbles", "Cellos", "Good News", "Jester", "Organ", "Superstar", "Trinoids", "Whisper", "Wobble", "Zarvox", "Junior", "Ralph", "Kathy", "Fred"]);
function rank(locale = ""): number {
  const mine = (Intl.DateTimeFormat().resolvedOptions().locale || "en-US").split("-")[0] ?? "en";
  return locale.startsWith(mine) ? 0 : locale.startsWith("en") || locale.startsWith("zh") ? 1 : 2;
}

export async function systemVoices(): Promise<VoiceInfo[]> {
  if (process.platform !== "darwin") return [];
  const out = await new Response(Bun.spawn(["say", "-v", "?"]).stdout).text();
  return out
    .split("\n")
    .map((l) => l.match(/^(.+?)\s+([a-z]{2,3}_[A-Z0-9]{2,3})\s+#\s*(.*)$/))
    .filter(Boolean)
    .map((m) => ({ id: m![1]!.trim(), name: m![1]!.trim(), description: m![2]!.replace("_", "-") }))
    .filter((v) => !NOVELTY.has(v.id.replace(/ \(.*\)$/, "")))
    .sort((a, b) => rank(a.description) - rank(b.description));
}

/** Command that speaks text directly with the OS voice. */
export function systemSpeakCommand(text: string, voice: string | undefined, speed: number): string[] | null {
  if (process.platform === "darwin") {
    const cmd = ["say", "-r", String(Math.round(185 * speed))];
    if (voice) cmd.push("-v", voice);
    return [...cmd, "--", text];
  }
  if (process.platform === "win32") {
    const esc = text.replace(/'/g, "''");
    const v = voice ? `$s.SelectVoice('${voice.replace(/'/g, "''")}');` : "";
    return [
      "powershell",
      "-NoProfile",
      "-Command",
      `Add-Type -AssemblyName System.Speech;$s=New-Object System.Speech.Synthesis.SpeechSynthesizer;${v}$s.Rate=${Math.round((speed - 1) * 10)};$s.Speak('${esc}')`,
    ];
  }
  if (Bun.which("espeak-ng")) return ["espeak-ng", "-s", String(Math.round(170 * speed)), ...(voice ? ["-v", voice] : []), text];
  if (Bun.which("spd-say")) return ["spd-say", "-w", text];
  return null;
}

// ---------- dispatch ----------

export async function synthesize(cfg: Config, text: string, o: SynthOptions = {}): Promise<Audio> {
  const id = cfg.provider;
  const p = cfg.providers[id] ?? {};
  switch (id) {
    case "openrouter":
      return synthOpenRouter(p, text, o, cfg);
    case "elevenlabs":
      return synthEleven(p, text, o, cfg);
    case "fish":
      return synthFish(p, text, o, cfg);
    case "openai":
      return synthOpenAI(p, text, o, cfg);
    default:
      throw new ProviderError(`provider ${id} does not produce audio files`);
  }
}

export async function listModels(id: ProviderId): Promise<ModelInfo[]> {
  if (id === "openrouter") return openrouterModels();
  if (id === "elevenlabs") return ELEVEN_MODELS;
  if (id === "fish") return FISH_MODELS;
  return [];
}

export async function listVoices(cfg: Config, id: ProviderId, model?: string, query?: string): Promise<VoiceInfo[]> {
  const p = cfg.providers[id] ?? {};
  if (id === "openrouter") {
    const m = (await openrouterModels()).find((x) => x.id === (model || p.model));
    return (m?.voices ?? []).map((v) => ({ id: v, name: v }));
  }
  if (id === "elevenlabs") return elevenVoices(p);
  if (id === "fish") return fishVoices(p, query);
  if (id === "system") return systemVoices();
  if (id === "openai")
    return ["alloy", "ash", "ballad", "coral", "echo", "fable", "nova", "onyx", "sage", "shimmer", "verse"].map((v) => ({
      id: v,
      name: v,
    }));
  return [];
}
