import { chmodSync, existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import { CONFIG_PATH, YAP_HOME } from "./paths";

export type ProviderId = "openrouter" | "elevenlabs" | "fish" | "openai" | "system";

export interface ProviderConfig {
  apiKey?: string;
  baseUrl?: string;
  model?: string;
  voice?: string;
}

/** When the agent should open its mouth. Injected into the agent's instructions. */
export type Chattiness = "milestones" | "every_turn" | "on_request";

export interface Config {
  enabled: boolean;
  provider: ProviderId;
  providers: Record<ProviderId, ProviderConfig>;
  speed: number;
  volume: number; // 0..1
  chattiness: Chattiness;
  /** Free-text persona / delivery style the user wants, e.g. "warm, dry humor, a bit brief". */
  style: string;
  /** Preferred spoken language. "auto" = follow the user. */
  language: string;
  /** Max seconds of speech per utterance the agent should aim for. */
  maxSeconds: number;
}

export const DEFAULT_CONFIG: Config = {
  enabled: true,
  provider: "system",
  providers: {
    openrouter: { model: "elevenlabs/eleven-flash-v2.5", voice: "sarah" },
    elevenlabs: { model: "eleven_flash_v2_5", voice: "" },
    fish: { model: "s3-pro", voice: "" },
    openai: { baseUrl: "https://api.openai.com/v1", model: "gpt-4o-mini-tts", voice: "alloy" },
    system: { voice: "" },
  },
  speed: 1,
  volume: 1,
  chattiness: "milestones",
  style: "",
  language: "auto",
  maxSeconds: 20,
};

function merge(base: any, over: any): any {
  if (typeof base !== "object" || base === null || Array.isArray(base)) return over ?? base;
  const out: any = { ...base };
  for (const k of Object.keys(over ?? {})) out[k] = merge(base[k], over[k]);
  return out;
}

export function loadConfig(): Config {
  try {
    if (existsSync(CONFIG_PATH)) {
      return merge(DEFAULT_CONFIG, JSON.parse(readFileSync(CONFIG_PATH, "utf8")));
    }
  } catch (e) {
    console.error(`[yap] could not read ${CONFIG_PATH}: ${e}`);
  }
  // First run: pick up keys from the environment so power users get zero-config.
  const c: Config = structuredClone(DEFAULT_CONFIG);
  if (process.env.OPENROUTER_API_KEY) {
    c.providers.openrouter.apiKey = process.env.OPENROUTER_API_KEY;
    c.provider = "openrouter";
  }
  if (process.env.ELEVENLABS_API_KEY) c.providers.elevenlabs.apiKey = process.env.ELEVENLABS_API_KEY;
  if (process.env.FISH_API_KEY) c.providers.fish.apiKey = process.env.FISH_API_KEY;
  if (process.env.OPENAI_API_KEY) c.providers.openai.apiKey = process.env.OPENAI_API_KEY;
  return c;
}

export function saveConfig(c: Config): void {
  mkdirSync(YAP_HOME, { recursive: true });
  writeFileSync(CONFIG_PATH, JSON.stringify(c, null, 2));
  try {
    chmodSync(CONFIG_PATH, 0o600); // holds API keys
  } catch {}
}

/** Config safe to send to the browser: keys replaced by a hint. */
export function redact(c: Config): any {
  const out: any = structuredClone(c);
  for (const p of Object.values(out.providers) as ProviderConfig[]) {
    if (p.apiKey) p.apiKey = `••••${p.apiKey.slice(-4)}`;
  }
  return out;
}

/** Apply a patch from the UI. Redacted keys coming back unchanged are ignored. */
export function applyPatch(c: Config, patch: any): Config {
  const next = merge(c, patch) as Config;
  for (const id of Object.keys(next.providers) as ProviderId[]) {
    const k = next.providers[id].apiKey;
    if (k && k.startsWith("••••")) next.providers[id].apiKey = c.providers[id].apiKey;
  }
  return next;
}
