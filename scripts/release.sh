#!/bin/sh
# Build, sign and notarize a release of yap, ready to publish.
#
# Produces target/release-out/yap-<version>.zip: a universal yap.app, signed with the
# Hallidai Developer ID and a secure timestamp, notarized by Apple and stapled, so it
# opens on any Mac without a warning, offline included.
#
# Also writes target/release-out/latest.json, which installs and updates read. It carries
# an Ed25519 signature over "yap\n<version>\n<sha256>\n" made with the release key, so
# an update is taken only when it is exactly what we published. The app checks it with
# the public key in resources/release-key.pub.
#
# Needs, in the login keychain:
# - the notarytool profile (default "yap-notary"; see `xcrun notarytool store-credentials`),
#   YAP_NOTARY_PROFILE overrides it;
# - the release key: generic password, service "yap-release-signing", account "ed25519",
#   an Ed25519 private key in PEM.
# And OpenSSL 3 (Homebrew's), for Ed25519.
set -eu
cd "$(dirname "$0")/.."

profile=${YAP_NOTARY_PROFILE:-yap-notary}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
out=target/release-out
app=target/universal/yap.app
zip="$out/yap-$version.zip"

YAP_RELEASE=1 scripts/build-universal.sh

rm -rf "$out"
mkdir -p "$out"

# Apple notarizes a zip; the ticket is then stapled to the app itself, and the app is
# zipped again so the published copy carries it.
ditto -c -k --keepParent "$app" "$out/notarize.zip"
xcrun notarytool submit "$out/notarize.zip" --keychain-profile "$profile" --wait
rm "$out/notarize.zip"
xcrun stapler staple "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose=2 "$app"

ditto -c -k --keepParent "$app" "$zip"
sha=$(shasum -a 256 "$zip" | cut -d' ' -f1)

# Sign version and checksum with the release key, and check it against the public key
# the app carries before writing anything out.
openssl=${OPENSSL:-/opt/homebrew/bin/openssl}
key=$(mktemp)
trap 'rm -f "$key"' EXIT INT TERM
security find-generic-password -s yap-release-signing -a ed25519 -w | xxd -r -p > "$key"
printf 'yap\n%s\n%s\n' "$version" "$sha" > "$out/signed.txt"
"$openssl" pkeyutl -sign -rawin -inkey "$key" -in "$out/signed.txt" -out "$out/signature.bin"
rm -f "$key"
pub=$(cat resources/release-key.pub)
printf '%s' "$pub" | base64 -d | cat scripts/ed25519-spki-prefix.der - > "$out/public.der"
"$openssl" pkeyutl -verify -rawin -pubin -keyform DER -inkey "$out/public.der" \
  -in "$out/signed.txt" -sigfile "$out/signature.bin" >/dev/null ||
  { echo "The release key doesn't match resources/release-key.pub." >&2; exit 1; }
signature=$(base64 < "$out/signature.bin" | tr -d '\n')
rm -f "$out/signed.txt" "$out/signature.bin" "$out/public.der"

base=${YAP_RELEASES:-https://releases.neethanwu.com/yap}
cat > "$out/latest.json" <<JSON
{
  "version": "$version",
  "url": "$base/yap-$version.zip",
  "sha256": "$sha",
  "signature": "$signature",
  "minimum_macos": "14.4",
  "published": "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
}
JSON
echo "Ready: $zip ($version), signed. Publish with scripts/publish.sh."
