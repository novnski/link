#!/bin/sh
# Build a local bundle. Never replace an installed app from a build command.
set -eu
cd "$(dirname "$0")"
[ "$(uname -s)" = Darwin ] || { echo "macOS and Xcode are required" >&2; exit 1; }
mkdir -p target
stage="$(mktemp -d target/link-app.XXXXXX)"
trap 'rm -rf "$stage"' EXIT
bundle="$stage/Link.app"
destination=target/Link.app
mkdir -p "$bundle/Contents/MacOS" "$bundle/Contents/Resources" "$stage/Link.iconset"
cp Info.plist "$bundle/Contents/Info.plist"
plutil -lint "$bundle/Contents/Info.plist"
mode=${1:-}
case "$mode" in
    --gpui)
        # Retain the original renderer as a separately measured reference.
        cargo build --locked --release --target-dir target
        install -m 755 target/release/link-desktop "$bundle/Contents/MacOS/Link"
        strip "$bundle/Contents/MacOS/Link"
        destination=target/Link-GPUI.app
        ;;
    ""|--journey|--package)
        if [ "$mode" = --journey ]; then
            destination=target/journey/Link.app
            plutil -replace CFBundleIdentifier -string io.github.novnski.link.journey "$bundle/Contents/Info.plist"
            # Start as an accessory before SwiftUI creates the first test window.
            plutil -insert LSUIElement -bool YES "$bundle/Contents/Info.plist"
            mkdir -p target/journey
            (cd .. && cargo build --locked)
            helper=../target/debug/mlink
            set -- -D LINK_JOURNEY bench/NativeJourney.swift
        elif [ "$mode" = --package ]; then
            # Release packaging supplies the CLI already built by dist.
            helper=$2
            destination=target/package/Link.app
            mkdir -p target/package
            set --
        else
            (cd .. && cargo build --release --locked)
            helper=../target/release/mlink
            set --
        fi
        mkdir -p "$bundle/Contents/Helpers"
        cp ../src/library/art/index.json ../src/library/art/marks.json ../src/library/art/NOTICE.txt Geist-Variable.ttf "$bundle/Contents/Resources/"
        install -m 755 "$helper" "$bundle/Contents/Helpers/mlink"
        if [ -z "$mode" ]; then
            strip "$bundle/Contents/Helpers/mlink"
        fi
        if [ "$mode" != --package ] || ! codesign --verify --strict "$bundle/Contents/Helpers/mlink" 2>/dev/null; then
            codesign --force --sign - "$bundle/Contents/Helpers/mlink"
        fi
        xcrun --sdk macosx swiftc -parse-as-library -swift-version 5 -Osize -whole-module-optimization \
            -target "$(uname -m)-apple-macosx13.0" -module-name LinkDesktop \
            Swift/*.swift "$@" -o "$bundle/Contents/MacOS/Link"
        if [ "$mode" != --journey ]; then
            strip "$bundle/Contents/MacOS/Link"
        fi
        ;;
    *) echo "Usage: $0 [--journey|--gpui|--package /path/to/mlink]" >&2; exit 2 ;;
esac
xcrun swift icon.swift "$stage/Link.iconset"
iconutil -c icns "$stage/Link.iconset" -o "$bundle/Contents/Resources/Link.icns"
if command -v python3 >/dev/null 2>&1; then
    python3 ../scripts/optimize-art.py --icns "$bundle/Contents/Resources/Link.icns"
fi
codesign --force --sign - "$bundle"
codesign --verify --strict --deep "$bundle"
if [ -e "$destination" ]; then
    mv "$destination" "$stage/prior.app"
fi
mv "$bundle" "$destination"
echo "Built desktop/$destination"
