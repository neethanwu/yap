// Cross-compile the single-file binary for every supported platform.
import { $ } from "bun";

const targets = [
  ["bun-darwin-arm64", "yap-darwin-arm64"],
  ["bun-darwin-x64", "yap-darwin-x64"],
  ["bun-linux-x64", "yap-linux-x64"],
  ["bun-linux-arm64", "yap-linux-arm64"],
  ["bun-windows-x64", "yap-windows-x64.exe"],
] as const;

await $`rm -rf dist && mkdir -p dist`;
for (const [target, out] of targets) {
  await $`bun build src/cli.ts --compile --minify --target=${target} --outfile dist/${out}`;
}
await $`cd dist && shasum -a 256 yap-* > SHA256SUMS`;
console.log("built:", targets.map(([, o]) => o).join(", "));
