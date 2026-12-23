#!/bin/sh
# Build a double-clickable app: target/Claudex Terminal.app
# "./bundle.sh install" also puts it in /Applications
set -e
cd "$(dirname "$0")"
cargo build --release
DEST="target/Claudex Terminal.app"
# Built aside and swapped in, so that a running copy is not overwritten
APP="target/bundle/Claudex Terminal.app"
rm -rf target/bundle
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
if [ -e "$DEST" ]; then mv "$DEST" target/bundle/previous.app; fi
mv "$APP" "$DEST"
rm -rf target/bundle
echo "Built: $PWD/$DEST"

if [ "$1" = install ]; then
  INSTALLED="/Applications/Claudex Terminal.app"
  NEW="/Applications/.Claudex Terminal.new.app"
  rm -rf "$NEW"
  ditto "$DEST" "$NEW"
  codesign --verify "$NEW"
  rm -rf "$INSTALLED"
  mv "$NEW" "$INSTALLED"
  echo "Installed: $INSTALLED"
fi
