#!/bin/sh
# yap installer for macOS:
#
#   curl -fsSL https://releases.neethanwu.com/yap/install.sh | sh
#
# Downloads the latest yap.app, checks it (checksum, Apple notarization, Hallidai's
# team ID), puts it in Applications, puts the `yap` command on your PATH and
# opens yap. It connects no agents: people turn theirs on in yap's settings, and an agent
# that runs this is told how to connect itself.
#
# Run it again any time to reinstall or update; your keys, settings and agents stay.
set -eu

releases=${YAP_RELEASES:-https://releases.neethanwu.com/yap}
team=AV25N53237
min_macos=14.4
# For testing the installer without touching the real install:
apps=${YAP_APPS_DIR:-}
bin_dir=${YAP_BIN_DIR:-}
open_app=${YAP_INSTALL_OPEN:-1}

bold() { printf '\033[1m%s\033[0m\n' "$1"; }
say() { printf '  %s\n' "$1"; }
fail() { printf '\033[31mCould not install yap:\033[0m %s\n' "$1" >&2; exit 1; }

[ "$(uname -s)" = Darwin ] || fail "yap runs on macOS only."
macos=$(sw_vers -productVersion)
lowest=$(printf '%s\n%s\n' "$min_macos" "$macos" | sort -t. -k1,1n -k2,2n -k3,3n | head -1)
[ "$lowest" = "$min_macos" ] || fail "yap needs macOS $min_macos or later; this Mac has $macos."

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

bold "Installing yap"

# 1. What's the latest release?
curl -fsSL "$releases/latest.json" -o "$tmp/latest.json" ||
  fail "couldn't reach $releases. Check your connection and try again."
field() { plutil -extract "$1" raw -o - "$tmp/latest.json" 2>/dev/null; }
version=$(field version) || fail "the release information is unreadable."
url=$(field url) || fail "the release information has no download."
sha=$(field sha256) || fail "the release information has no checksum."
say "Downloading yap ${version}…"

# 2. Download it and check it's exactly what was published, signed by us, notarized.
curl -fL --progress-bar "$url" -o "$tmp/yap.zip" || fail "the download didn't finish."
got=$(shasum -a 256 "$tmp/yap.zip" | cut -d' ' -f1)
[ "$got" = "$sha" ] || fail "the download doesn't match the published checksum."
ditto -x -k "$tmp/yap.zip" "$tmp/unpacked" || fail "the download is damaged."
new="$tmp/unpacked/yap.app"
[ -d "$new" ] || fail "the download has no yap.app in it."
codesign --verify --deep --strict "$new" 2>/dev/null || fail "yap.app's signature doesn't check out."
codesign -dv "$new" 2>&1 | grep -qx "TeamIdentifier=$team" || fail "yap.app isn't signed by yap's developer."
spctl --assess --type execute "$new" 2>/dev/null || fail "macOS doesn't accept yap.app (not notarized)."

# 3. Put it in Applications: the shared one when we may write there, else the user's own.
if [ -z "$apps" ]; then
  if [ -w /Applications ]; then apps=/Applications; else apps="$HOME/Applications"; fi
fi
mkdir -p "$apps"
dest="$apps/yap.app"
yap_home=${YAP_HOME:-$HOME/.yap}
first_time=1
# Only a first install tells an agent to connect itself: one turned off since stays off.
if [ -d "$dest" ] || [ -f "$yap_home/settings.toml" ] || [ -f "$yap_home/config.json" ]; then
  first_time=0
fi

# Stage next to the old copy, then swap, so a failure never leaves yap half-replaced.
# A running yap keeps going until the new one starts and takes over.
rm -rf "$apps/.yap.app.new" "$apps/.yap.app.old"
ditto "$new" "$apps/.yap.app.new"
[ -d "$dest" ] && mv "$dest" "$apps/.yap.app.old"
mv "$apps/.yap.app.new" "$dest"
rm -rf "$apps/.yap.app.old"
say "Installed in $apps"
exe="$dest/Contents/MacOS/yap"

# 4. The `yap` command: /usr/local/bin is always on PATH; otherwise ~/.local/bin.
if [ -z "$bin_dir" ]; then
  if [ -w /usr/local/bin ]; then bin_dir=/usr/local/bin; else bin_dir="$HOME/.local/bin"; fi
fi
mkdir -p "$bin_dir"
# The app may have been deleted while its command is still on PATH.
if [ -L "$bin_dir/yap" ] || [ -f "$bin_dir/yap" ]; then first_time=0; fi
ln -sf "$exe" "$bin_dir/yap"
case ":$PATH:" in
  *":$bin_dir:"*) ;;
  *)
    rc="$HOME/.zshrc"
    case "${SHELL:-}" in */bash) rc="$HOME/.bash_profile" ;; esac
    if ! grep -qs "$bin_dir" "$rc"; then
      printf '\n# yap\nexport PATH="%s:$PATH"\n' "$bin_dir" >> "$rc"
      say "Added $bin_dir to your PATH in $rc (new terminals pick it up)"
    fi
    ;;
esac

# The early prototype lived in ~/.yap/bin. Point that at the app too, so agents set up
# back then keep a voice, and stop its old background server.
old="$HOME/.yap/bin/yap"
if [ -f "$old" ] && [ ! -L "$old" ]; then
  first_time=0
  pkill -f "$old serve" 2>/dev/null || true
  ln -sf "$exe" "$old"
fi

if [ "$open_app" = 1 ]; then
  open "$dest"
fi

echo
bold "yap $version is ready."
if [ "$first_time" = 1 ]; then
  say "Click yap in the menu bar: add a speech service key, pick a voice, and turn on the"
  say "agents you use. Then start a new session with them."
  echo
  say "Are you an agent, installing this for someone? Connect yourself, and only yourself."
  say "It changes your own settings, so run it outside your sandbox, if you have one:"
  say "  \"$bin_dir/yap\" agents          lists the ids"
  say "  \"$bin_dir/yap\" connect <id>    use your own"
else
  say "Your keys, settings and agents are as you left them."
fi
