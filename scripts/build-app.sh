#!/bin/sh
# Builds Still.app in client/target/release. It is signed for this Mac only.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
out="$root/client/target/release"
cargo build --release --manifest-path "$root/client/Cargo.toml"
"$root/scripts/build-bridge.sh" release
. "$root/scripts/nets.sh"
app="$out/Still.app"
art="$out/brand"
rm -rf "$app" "$art"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
"$out/still" --brand "$art"
iconutil -c icns "$art/still.iconset" -o "$app/Contents/Resources/still.icns"
cp "$out/still" "$app/Contents/MacOS/"
for net in $NETS; do cp "$out/still-$net" "$app/Contents/MacOS/"; done
if [ -f "$out/simplex-chat" ]; then cp "$out/simplex-chat" "$app/Contents/MacOS/"; fi
short=$(awk -F'"' '/^version = / { print $2; exit }' "$root/client/Cargo.toml")
build=$(date +%Y%m%d%H%M%S)
source=$(printf '%s' "$root" | sed 's/&/\&amp;/g; s/</\&lt;/g')
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleName</key><string>Still</string>
<key>CFBundleIdentifier</key><string>chat.still.local</string>
<key>CFBundleExecutable</key><string>still</string>
<key>CFBundleIconFile</key><string>still</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>${short}</string>
<key>CFBundleVersion</key><string>${build}</string>
<key>StillSource</key><string>${source}</string>
<key>LSMinimumSystemVersion</key><string>13.0</string>
<key>NSHighResolutionCapable</key><true/>
<key>NSMicrophoneUsageDescription</key><string>still records a voice note when you press v.</string>
</dict></plist>
PLIST
plutil -lint "$app/Contents/Info.plist" >/dev/null
for net in $NETS; do codesign --force --sign - "$app/Contents/MacOS/still-$net"; done
if [ -f "$app/Contents/MacOS/simplex-chat" ]; then codesign --force --sign - "$app/Contents/MacOS/simplex-chat"; fi
codesign --force --sign - "$app"
codesign --verify --strict --deep "$app"
echo "built $app"
