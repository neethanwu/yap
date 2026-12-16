import { homedir } from "node:os";
import { join } from "node:path";

export const VERSION = "0.1.0";
export const PORT = Number(process.env.YAP_PORT || 7927);
export const HOST = "127.0.0.1";
export const BASE_URL = `http://${HOST}:${PORT}`;

export const YAP_HOME = process.env.YAP_HOME || join(homedir(), ".yap");
export const CONFIG_PATH = join(YAP_HOME, "config.json");
export const HISTORY_PATH = join(YAP_HOME, "history.jsonl");
export const LOG_PATH = join(YAP_HOME, "daemon.log");

/** True when running as a `bun build --compile` binary. */
export function isCompiled(): boolean {
  const main = Bun.main || "";
  return main.startsWith("/$bunfs") || main.includes("~BUN");
}

/** The argv prefix that re-invokes this program, in dev or compiled. */
export function selfCommand(): string[] {
  return isCompiled() ? [process.execPath] : [process.execPath, Bun.main];
}
