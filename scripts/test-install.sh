#!/bin/sh
# Exercise the local installer offline with a fake app and an isolated home.
set -eu
PATH=/usr/bin:/bin
cd "$(dirname "$0")/.."
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
home="$root/home"
apps="$root/Applications"
bin="$root/bin"
tools="$root/tools"
mkdir -p "$home/.codex" "$home/.claude" "$bin" "$tools" "$root/tmp"

# Limit PATH to the utilities below. Stub the download, verification and launch.
for tool in sort head mktemp rm cut grep mkdir mv ln cp sed; do
  ln -s "$(command -v "$tool")" "$tools/$tool"
done
cat > "$tools/stub" <<'STUB'
#!/bin/sh
set -eu
case "${0##*/}" in
  uname) echo Darwin ;;
  sw_vers) echo 14.4 ;;
  curl|spctl) ;;
  plutil)
    case "$2" in
      version) echo 1.2.3 ;;
      url) echo https://example.invalid/yap.zip ;;
      sha256) echo test-checksum ;;
      *) exit 1 ;;
    esac ;;
  shasum) echo test-checksum ;;
  codesign) echo TeamIdentifier=AV25N53237 ;;
  ditto)
    if [ "$1" = -x ]; then
      mkdir -p "$4/yap.app/Contents/MacOS"
      cp "$ROOT/tools/stub" "$4/yap.app/Contents/MacOS/yap"
    else
      cp -R "$1" "$2"
    fi ;;
  open|yap) echo "${0##*/} $*" >> "$ROOT/calls" ;;
esac
STUB
chmod +x "$tools/stub"
for tool in uname sw_vers curl spctl plutil shasum codesign ditto open; do
  ln -s stub "$tools/$tool"
done

check_install() {
  echo "Testing $1"
  cp -R "$home" "$root/before"
  : > "$root/calls"
  env -i ROOT="$root" HOME="$home" TMPDIR="$root/tmp" PATH="$tools:$bin" \
    YAP_HOME="$home/.yap" YAP_AGENT_HOME="$home" YAP_KEYCHAIN=file \
    YAP_RELEASES=https://example.invalid YAP_APPS_DIR="$apps" YAP_BIN_DIR="$bin" \
    /bin/sh < install.sh > "$root/output"
  # Check calls directly because piping a failed yap command through sed can hide it.
  echo "open $apps/yap.app" | diff -u - "$root/calls"
  diff -ru "$root/before" "$home"
  rm -rf "$root/before"
  test -x "$bin/yap"
  test "$(readlink "$bin/yap")" = "$apps/yap.app/Contents/MacOS/yap"
  grep -Fq "$2" "$root/output" || { cat "$root/output"; exit 1; }
}

echo 'model = "my-model"' > "$home/.codex/config.toml"
echo 'Keep my instructions.' > "$home/.codex/AGENTS.md"
echo '{"mcpServers":{"other":{"command":"other"}}}' > "$home/.claude.json"
check_install "first install with two agents off" "Settings → Agents"

# Codex already has yap, Claude Code is still off.
printf '\n[mcp_servers.yap]\ncommand = "%s/yap"\nargs = ["mcp"]\n' "$bin" >> "$home/.codex/config.toml"
kept="Your keys, settings and agents are as you left them."
check_install "existing app without settings" "$kept"
rm -rf "$apps/yap.app"
check_install "existing connection without app or settings" "Settings → Agents"
mkdir -p "$home/.yap"
echo 'sound = false' > "$home/.yap/settings.toml"
check_install "update with existing settings" "$kept"
rm -rf "$apps/yap.app"
check_install "reinstall with settings but no app" "$kept"
