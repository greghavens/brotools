#!/usr/bin/env bash
# Build target/release/Bro Tools.app. Run from the repository root on macOS.
# Usage: packaging/macos/bundle.sh [universal]. Without it, builds for this Mac only.
set -euo pipefail
test "$(uname -s)" = Darwin
targets=("$(rustc -vV | sed -n 's/^host: //p')")
if [ "${1:-}" = universal ]; then targets=(aarch64-apple-darwin x86_64-apple-darwin); fi
version=$(scripts/version.sh)
# CoreAudio calls in CPAL need this version. The build and the bundle must agree.
MACOSX_DEPLOYMENT_TARGET=$(plutil -extract LSMinimumSystemVersion raw packaging/macos/Info.plist)
export MACOSX_DEPLOYMENT_TARGET
app="target/release/Bro Tools.app"
bundle="$app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
binaries=() helpers=()
for target in "${targets[@]}"; do
  cargo build --release --locked -p brotools --bin brotools --target "$target" --features "${FEATURES:-}"
  binaries+=("target/$target/release/brotools")
  cargo build --release --locked -p brotools-plugin-native --bin brotools-plugin-helper --target "$target"
  helpers+=("target/$target/release/brotools-plugin-helper")
done
lipo -create -output "$bundle/MacOS/brotools" "${binaries[@]}"
lipo -create -output "$bundle/MacOS/brotools-plugin-helper" "${helpers[@]}"
chmod 755 "$bundle/MacOS/brotools" "$bundle/MacOS/brotools-plugin-helper"
install -m644 packaging/macos/Info.plist "$bundle/Info.plist"
plutil -replace CFBundleShortVersionString -string "${version%%[-+]*}" "$bundle/Info.plist"
plutil -replace CFBundleVersion -string "${version%%[-+]*}" "$bundle/Info.plist"
install -m644 LICENSE "$bundle/Resources/LICENSE"
scripts/notices.sh "$bundle/Resources" "${targets[@]}"
icons=$(mktemp -d)/brotools.iconset
mkdir "$icons"
for size in 16 32 128 256 512; do
  install -m644 "assets/brand/brotools-$size.png" "$icons/icon_${size}x$size.png"
done
for size in 16 32 128 256 512; do
  install -m644 "assets/brand/brotools-$((size*2)).png" "$icons/icon_${size}x$size@2x.png"
done
iconutil -c icns -o "$bundle/Resources/brotools.icns" "$icons"
plutil -lint "$bundle/Info.plist"
codesign --force --sign - "$bundle/MacOS/brotools-plugin-helper"
codesign --force --sign - "$app"
codesign --verify --strict "$app"
