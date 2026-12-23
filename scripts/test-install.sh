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
  if [ "$2" = first ]; then
    grep -Fq "First install. The yap command is at $bin/yap" "$root/output"
    grep -Fq "Settings → Agents" "$root/output"
  else
    if grep -Fq "First install" "$root/output"; then
      echo "Unexpected invitation to connect on reinstall" >&2
      exit 1
    fi
    grep -Fq "Your keys, settings and agents are as you left them." "$root/output"
  fi
}

echo 'model = "my-model"' > "$home/.codex/config.toml"
echo 'Keep my instructions.' > "$home/.codex/AGENTS.md"
echo '{"mcpServers":{"other":{"command":"other"}}}' > "$home/.claude.json"
check_install "first install with two agents off" first

# Codex already has yap, Claude Code is still off.
printf '\n[mcp_servers.yap]\ncommand = "%s/yap"\nargs = ["mcp"]\n' "$bin" >> "$home/.codex/config.toml"
rm "$bin/yap"
check_install "existing app without settings or CLI" existing
rm -rf "$apps/yap.app"
check_install "surviving CLI link without app or settings" existing
mkdir -p "$home/.yap"
echo 'sound = false' > "$home/.yap/settings.toml"
check_install "update with existing settings" existing
rm -rf "$apps/yap.app" "$bin/yap"
check_install "reinstall with settings alone" existing
rm -rf "$apps/yap.app" "$bin/yap" "$home/.yap/settings.toml"
echo '{}' > "$home/.yap/config.json"
check_install "prototype config without app or CLI" existing
rm -rf "$apps/yap.app" "$bin/yap" "$home/.yap/config.json"
# Only the agent can see this surviving connection via 'yap agents'.
check_install "agent config alone survives a fresh install" first
