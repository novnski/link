#!/bin/sh
# Build a local bundle. Never replace an installed app from a build command.
set -eu
cd "$(dirname "$0")"
[ "$(uname -s)" = Darwin ] || { echo "macOS and Xcode are required" >&2; exit 1; }
cargo build --locked --release --target-dir target
stage="$(mktemp -d target/link-app.XXXXXX)"
trap 'rm -rf "$stage"' EXIT
bundle="$stage/Link.app"
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$stage/Link.iconset"
cp Info.plist "$bundle/Contents/Info.plist"
plutil -lint "$bundle/Contents/Info.plist"
install -m 755 target/release/link-desktop "$bundle/Contents/MacOS/Link"
xcrun swift icon.swift "$stage/Link.iconset"
iconutil -c icns "$stage/Link.iconset" -o "$bundle/Contents/Resources/Link.icns"
codesign --force --sign - "$bundle"
codesign --verify --strict "$bundle"
if [ -e target/Link.app ]; then
    mv target/Link.app "$stage/prior.app"
fi
mv "$bundle" target/Link.app
echo "Built desktop/target/Link.app"
