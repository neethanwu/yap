#!/bin/sh
# yap installer:  curl -fsSL https://raw.githubusercontent.com/neethanwu/yap/main/install.sh | sh
set -eu

REPO="${YAP_REPO:-neethanwu/yap}"
INSTALL_DIR="${YAP_INSTALL_DIR:-$HOME/.yap/bin}"
VERSION="${YAP_VERSION:-latest}"

bold() { printf '\033[1m%s\033[0m\n' "$1"; }
err() { printf '\033[31merror:\033[0m %s\n' "$1" >&2; exit 1; }

os=$(uname -s | tr '[:upper:]' '[:lower:]')
arch=$(uname -m)
case "$os" in
  darwin|linux) ;;
  msys*|mingw*|cygwin*) err "On Windows, run in PowerShell:  irm https://raw.githubusercontent.com/$REPO/main/install.ps1 | iex" ;;
  *) err "unsupported OS: $os" ;;
esac
case "$arch" in
  x86_64|amd64) arch=x64 ;;
  arm64|aarch64) arch=arm64 ;;
  *) err "unsupported CPU: $arch" ;;
esac
# Apple Silicon running a Rosetta shell still wants the native build.
if [ "$os" = darwin ] && [ "$arch" = x64 ] && [ "$(sysctl -n sysctl.proc_translated 2>/dev/null || echo 0)" = 1 ]; then arch=arm64; fi

asset="yap-$os-$arch"
if [ "$VERSION" = latest ]; then
  url="https://github.com/$REPO/releases/latest/download/$asset"
else
  url="https://github.com/$REPO/releases/download/$VERSION/$asset"
fi
url="${YAP_BINARY_URL:-$url}"

bold "Installing yap ($os/$arch)…"
mkdir -p "$INSTALL_DIR"
tmp="$INSTALL_DIR/.yap.download"
curl -fL# "$url" -o "$tmp" || err "download failed: $url"
chmod +x "$tmp"
# Stop a running daemon so the new binary takes over.
curl -fs -X POST -H 'content-type: application/json' -d '{}' "http://127.0.0.1:${YAP_PORT:-7927}/api/stop" >/dev/null 2>&1 || true
pkill -f "$INSTALL_DIR/yap serve" >/dev/null 2>&1 || true
mv "$tmp" "$INSTALL_DIR/yap"
[ "$os" = darwin ] && xattr -d com.apple.quarantine "$INSTALL_DIR/yap" 2>/dev/null || true

# Put yap on PATH for future shells.
case ":$PATH:" in
  *":$INSTALL_DIR:"*) ;;
  *)
    line="export PATH=\"$INSTALL_DIR:\$PATH\""
    for rc in "$HOME/.zshrc" "$HOME/.bashrc" "$HOME/.profile"; do
      if [ -f "$rc" ] && ! grep -qs "$INSTALL_DIR" "$rc"; then printf '\n# yap\n%s\n' "$line" >> "$rc"; fi
    done
    if command -v fish >/dev/null 2>&1; then
      mkdir -p "$HOME/.config/fish/conf.d"
      echo "fish_add_path $INSTALL_DIR" > "$HOME/.config/fish/conf.d/yap.fish"
    fi
    ;;
esac

bold "Connecting yap to your agents…"
"$INSTALL_DIR/yap" setup

echo
bold "Done. yap is ready to talk."
echo "  Settings:   yap            (opens in your browser)"
echo "  Try it:     yap say \"hello\""
echo "  Restart your agent (Claude Code, Codex, Cursor…) so it picks up its new voice."
