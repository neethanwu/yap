#!/bin/sh
# Build a release yap for this Mac and sign it, so the keychain keeps trusting it.
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p yap
scripts/sign.sh target/release/yap
