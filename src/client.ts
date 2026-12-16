/** Talks to the daemon, starting it in the background if it is not running. */
import { spawn } from "node:child_process";
import { closeSync, mkdirSync, openSync } from "node:fs";
import { BASE_URL, LOG_PATH, YAP_HOME, selfCommand } from "./paths";

async function healthy(): Promise<boolean> {
  try {
    const r = await fetch(`${BASE_URL}/api/health`, { signal: AbortSignal.timeout(800) });
    return r.ok;
  } catch {
    return false;
  }
}

export async function ensureDaemon(): Promise<void> {
  if (await healthy()) return;
  mkdirSync(YAP_HOME, { recursive: true });
  const log = openSync(LOG_PATH, "a");
  const [cmd = "yap", ...args] = selfCommand();
  const child = spawn(cmd, [...args, "serve"], { detached: true, stdio: ["ignore", log, log] as any });
  child.unref();
  closeSync(log);
  for (let i = 0; i < 50; i++) {
    await Bun.sleep(100);
    if (await healthy()) return;
  }
  throw new Error(`yap daemon did not start; see ${LOG_PATH}`);
}

export async function api<T = any>(path: string, body?: unknown): Promise<T> {
  await ensureDaemon();
  const res = await fetch(`${BASE_URL}${path}`, {
    method: body === undefined ? "GET" : "POST",
    headers: body === undefined ? {} : { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const ct = res.headers.get("content-type") || "";
  const data: any = ct.includes("json") ? await res.json() : await res.text();
  if (!res.ok) throw new Error(data?.error ?? String(data));
  return data as T;
}
