#!/bin/sh
# Build one universal (arm64 + x86_64) macOS binary at target/universal/yap.
# Also wraps it in target/universal/yap.app. scripts/release.sh notarizes it.
set -eu
cd "$(dirname "$0")/.."

for target in aarch64-apple-darwin x86_64-apple-darwin; do
  cargo build --release --locked --target "$target" -p yap
done

mkdir -p target/universal
lipo -create \
  target/aarch64-apple-darwin/release/yap \
  target/x86_64-apple-darwin/release/yap \
  -output target/universal/yap

lipo -info target/universal/yap
if [ "${YAP_SIGN:-1}" = 1 ]; then
  scripts/sign.sh target/universal/yap
fi
scripts/bundle.sh target/universal/yap target/universal
