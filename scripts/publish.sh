#!/bin/sh
# Publish what scripts/release.sh built to releases.neethanwu.com/yap/.
#
# The zip goes up first and never changes afterwards, so it is cached for a long time.
# latest.json goes up last: the moment it lands, installs and updates move to the new
# version. install.sh is refreshed alongside. Uses the wrangler login on this Mac.
set -eu
cd "$(dirname "$0")/.."

bucket=${YAP_BUCKET:-neethanwu-releases}
out=target/release-out
version=$(plutil -extract version raw -o - "$out/latest.json")
zip="$out/yap-$version.zip"
[ -f "$zip" ] || { echo "No $zip; run scripts/release.sh first." >&2; exit 1; }

put() {
  npx -y wrangler r2 object put "$bucket/yap/$1" --file "$2" --content-type "$3" \
    --cache-control "$4" --remote
}
put "yap-$version.zip" "$zip" application/zip "public, max-age=31536000, immutable"
put install.sh install.sh "text/x-shellscript; charset=utf-8" "public, max-age=300"
put latest.json "$out/latest.json" "application/json" "public, max-age=60"
echo "Published yap $version: https://releases.neethanwu.com/yap/latest.json"
