/** Plays audio files with whatever the OS already has. No native deps, so one binary runs everywhere. */
import { mkdirSync, unlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import type { Audio } from "./providers";

const TMP = join(tmpdir(), "yap-audio");
mkdirSync(TMP, { recursive: true });

export function pcmToWav(pcm: Uint8Array, sampleRate = 24000, channels = 1, bits = 16): Uint8Array {
  const header = new ArrayBuffer(44);
  const v = new DataView(header);
  const w = (o: number, s: string) => [...s].forEach((c, i) => v.setUint8(o + i, c.charCodeAt(0)));
  w(0, "RIFF");
  v.setUint32(4, 36 + pcm.length, true);
  w(8, "WAVE");
  w(12, "fmt ");
  v.setUint32(16, 16, true);
  v.setUint16(20, 1, true);
  v.setUint16(22, channels, true);
  v.setUint32(24, sampleRate, true);
  v.setUint32(28, (sampleRate * channels * bits) / 8, true);
  v.setUint16(32, (channels * bits) / 8, true);
  v.setUint16(34, bits, true);
  w(36, "data");
  v.setUint32(40, pcm.length, true);
  const out = new Uint8Array(44 + pcm.length);
  out.set(new Uint8Array(header), 0);
  out.set(pcm, 44);
  return out;
}

function playerCommand(file: string, volume: number): string[] {
  if (process.platform === "darwin") return ["afplay", "-v", String(volume), file];
  if (Bun.which("ffplay"))
    return ["ffplay", "-nodisp", "-autoexit", "-loglevel", "quiet", "-volume", String(Math.round(volume * 100)), file];
  if (Bun.which("mpv")) return ["mpv", "--no-video", "--really-quiet", `--volume=${Math.round(volume * 100)}`, file];
  if (process.platform === "win32") {
    const f = file.replace(/'/g, "''");
    return [
      "powershell",
      "-NoProfile",
      "-Command",
      `Add-Type -AssemblyName presentationCore;$p=New-Object System.Windows.Media.MediaPlayer;$p.Volume=${volume};$p.Open([uri]'${f}');$p.Play();while(-not $p.NaturalDuration.HasTimeSpan){Start-Sleep -m 50};Start-Sleep -m ([int]$p.NaturalDuration.TimeSpan.TotalMilliseconds+100)`,
    ];
  }
  if (file.endsWith(".wav")) {
    if (Bun.which("paplay")) return ["paplay", file];
    if (Bun.which("aplay")) return ["aplay", "-q", file];
  }
  throw new Error("No audio player found. Install ffmpeg (ffplay) or mpv.");
}

/** Linux without ffplay/mpv can only play wav. */
export function needsWav(): boolean {
  return process.platform === "linux" && !Bun.which("ffplay") && !Bun.which("mpv");
}

export interface Playing {
  done: Promise<void>;
  stop(): void;
}

export function playAudio(audio: Audio, volume: number): Playing {
  let bytes = audio.bytes;
  let ext = audio.format;
  if (ext === "pcm") {
    bytes = pcmToWav(bytes, audio.sampleRate ?? 24000);
    ext = "wav";
  }
  const file = join(TMP, `${Date.now()}-${Math.random().toString(36).slice(2)}.${ext}`);
  writeFileSync(file, bytes);
  return runCommand(playerCommand(file, volume), () => {
    try {
      unlinkSync(file);
    } catch {}
  });
}

export function runCommand(cmd: string[], cleanup?: () => void): Playing {
  const proc = Bun.spawn(cmd, { stdout: "ignore", stderr: "ignore" });
  const done = proc.exited.then(() => cleanup?.());
  return { done, stop: () => proc.kill() };
}
