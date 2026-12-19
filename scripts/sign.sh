#!/bin/sh
# Sign a yap binary with the Hallidai Developer ID.
#
# The keychain trusts a signed binary by its team and identifier, not by the exact
# file, so after one "Always Allow" a rebuilt yap reads its keys without asking again.
# Unsigned builds look like a new app every time and get a password prompt.
#
# Usage: scripts/sign.sh [binary]   (default: target/release/yap)
# YAP_SIGN_IDENTITY overrides the identity; "-" signs ad hoc (no stable trust).
set -eu
cd "$(dirname "$0")/.."
# Day-to-day builds skip the timestamp server; release builds need it for notarization.
if [ "${YAP_RELEASE:-0}" = 1 ]; then timestamp=--timestamp; else timestamp=--timestamp=none; fi

bin=${1:-target/release/yap}
identity=${YAP_SIGN_IDENTITY:-"Developer ID Application: Hallidai Inc. (AV25N53237)"}

codesign --force --options runtime $timestamp \
  --identifier com.hallidai.yap --sign "$identity" "$bin"
codesign --verify --strict "$bin"
echo "Signed $bin as com.hallidai.yap"
