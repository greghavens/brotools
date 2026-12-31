#!/usr/bin/env bash
# Mount the DMG, copy the app out as a user would and run it. Opens no audio device.
# Usage: packaging/macos/smoke.sh DMG VERSION
set -euo pipefail
dmg=$1 version=$2
work=$(mktemp -d)
mkdir "$work/volume" "$work/installed"
hdiutil attach "$dmg" -nobrowse -readonly -mountpoint "$work/volume"
trap 'hdiutil detach "$work/volume" -force' EXIT
test "$(readlink "$work/volume/Applications")" = /Applications
ditto "$work/volume/Bro Tools.app" "$work/installed/Bro Tools.app"
app="$work/installed/Bro Tools.app"
codesign --verify --strict --deep "$app"
lipo "$app/Contents/MacOS/brotools" -verify_arch arm64 x86_64
helper="$app/Contents/MacOS/brotools-plugin-helper"
lipo "$helper" -verify_arch arm64 x86_64
# Alone it only says that Bro Tools has to start it, so it runs here.
("$helper" 2>&1 < /dev/null || true) | grep -q "only Bro Tools"
test "$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")" = "${version%%[-+]*}"
test "$("$app/Contents/MacOS/brotools" --version)" = "Bro Tools $version"
echo "The DMG mounts, and the app runs on $(uname -m)"
