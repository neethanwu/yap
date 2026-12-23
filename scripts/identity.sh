#!/bin/sh
# Print the identity to sign yap with.
#
# YAP_SIGN_IDENTITY wins when set. Otherwise it's the Hallidai Developer ID when this Mac
# has it, or "-" (an ad hoc signature, which needs no certificate) when it doesn't, so
# anyone can build yap. A release never falls back: it needs a real Developer ID.
set -eu

if [ -n "${YAP_SIGN_IDENTITY:-}" ]; then
  echo "$YAP_SIGN_IDENTITY"
  exit
fi

ours="Developer ID Application: Hallidai Inc. (AV25N53237)"
identities=$(security find-identity -v -p codesigning)
case "$identities" in
  *"$ours"*) echo "$ours" ;;
  *)
    if [ "${YAP_RELEASE:-0}" = 1 ]; then
      echo "A release needs a Developer ID. Set YAP_SIGN_IDENTITY to yours." >&2
      exit 1
    fi
    echo "Signing ad hoc: this build runs on this Mac only." >&2
    echo "-"
    ;;
esac
