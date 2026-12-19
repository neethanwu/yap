#!/bin/sh
# Wrap a built yap binary in yap.app and sign it.
#
# Usage: scripts/bundle.sh [binary] [out-dir]   (defaults: target/release/yap, target/release)
# YAP_SIGN=0 skips signing; YAP_SIGN_IDENTITY overrides the identity.
set -eu
cd "$(dirname "$0")/.."
# Day-to-day builds skip the timestamp server; release builds need it for notarization.
if [ "${YAP_RELEASE:-0}" = 1 ]; then timestamp=--timestamp; else timestamp=--timestamp=none; fi

bin=${1:-target/release/yap}
out=${2:-target/release}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
app="$out/yap.app"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/yap"

# The app icon, from the Paper design (resources/AppIcon.png, 1024 px).
iconset=$(mktemp -d)/AppIcon.iconset
mkdir -p "$iconset"
for size in 16 32 128 256 512; do
  sips -z $size $size resources/AppIcon.png --out "$iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double resources/AppIcon.png --out "$iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$iconset" -o "$app/Contents/Resources/AppIcon.icns"
rm -rf "$(dirname "$iconset")"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleIdentifier</key><string>com.hallidai.yap</string>
  <key>CFBundleName</key><string>yap</string>
  <key>CFBundleDisplayName</key><string>yap</string>
  <key>CFBundleExecutable</key><string>yap</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>LSMinimumSystemVersion</key><string>14.4</string>
  <key>LSUIElement</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSAppTransportSecurity</key>
  <dict><key>NSAllowsLocalNetworking</key><true/></dict>
  <key>NSAudioCaptureUsageDescription</key>
  <string>With "Lower other sounds while speaking" on, yap turns other apps down while it talks and back up when it's done. The sound passes through; nothing is recorded.</string>
</dict>
</plist>
PLIST

if [ "${YAP_SIGN:-1}" != 0 ]; then
  identity=${YAP_SIGN_IDENTITY:-"Developer ID Application: Hallidai Inc. (AV25N53237)"}
  codesign --force --options runtime $timestamp --sign "$identity" "$app"
  codesign --verify --strict "$app"
fi
echo "Built $app ($version)"
