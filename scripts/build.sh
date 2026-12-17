#!/bin/sh
# Build a release yap for this Mac and sign it, so the keychain keeps trusting it.
# Makes both the bare binary (target/release/yap) and the app (target/release/yap.app).
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p yap
scripts/sign.sh target/release/yap
scripts/bundle.sh target/release/yap target/release
