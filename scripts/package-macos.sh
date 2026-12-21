#!/bin/sh
# Builds target/package/Keel.app. Not signed or notarised: for this machine;
# scripts/sign-macos.sh does that in CI. VERSION and BUNDLE_ID can be set.
set -eu
cd "$(dirname "$0")/.."
cargo build --release -p keel-app -p keel-dotnet
version=${VERSION:-$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)}
app=target/package/Keel.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
# Made from assets/icon.svg.
cp assets/keel.icns "$app/Contents/Resources/"
cp "${CARGO_TARGET_DIR:-target}/release/keel" "$app/Contents/MacOS/keel"
# The .NET servers, a plugin; Keel adds it next to itself on upgrade.
cp "${CARGO_TARGET_DIR:-target}/release/keel-dotnet" "$app/Contents/MacOS/keel-dotnet"
cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Keel</string>
  <key>CFBundleIdentifier</key><string>${BUNDLE_ID:-local.keel}</string>
  <key>CFBundleExecutable</key><string>keel</string>
  <key>CFBundleIconFile</key><string>keel</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$version</string>
  <key>CFBundleVersion</key><string>$version</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
echo "Built $app. Install with: cp -R $app /Applications/"
