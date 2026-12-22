#!/bin/sh
# Build a double-clickable app: target/Claudex Terminal.app
set -e
cd "$(dirname "$0")"
cargo build --release
APP="target/Claudex Terminal.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/claudex-terminal "$APP/Contents/MacOS/"
cp ../assets/icon.icns "$APP/Contents/Resources/"
cat > "$APP/Contents/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Claudex Terminal</string>
  <key>CFBundleIdentifier</key><string>com.rocos.claudex.terminal</string>
  <key>CFBundleExecutable</key><string>claudex-terminal</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>LSMinimumSystemVersion</key><string>12.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$APP"
echo "Built: $PWD/$APP"
