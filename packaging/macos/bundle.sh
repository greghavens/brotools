#!/usr/bin/env bash
# Local development bundle. Run from the repository root on macOS.
set -euo pipefail
test "$(uname -s)" = Darwin
cargo build --release --locked -p brotools
bundle="target/release/Bro Tools.app/Contents"
mkdir -p "$bundle/MacOS" "$bundle/Resources"
install -m755 target/release/brotools "$bundle/MacOS/brotools"
install -m644 packaging/macos/Info.plist "$bundle/Info.plist"
install -m644 LICENSE "$bundle/Resources/LICENSE"
icons=$(mktemp -d)/brotools.iconset
mkdir "$icons"
for size in 16 32 128 256 512; do
  install -m644 "assets/brand/brotools-$size.png" "$icons/icon_${size}x$size.png"
done
for size in 16 128 256 512; do
  install -m644 "assets/brand/brotools-$((size*2)).png" "$icons/icon_${size}x$size@2x.png"
done
iconutil -c icns -o "$bundle/Resources/brotools.icns" "$icons"
plutil -lint "$bundle/Info.plist"
codesign --force --sign - "target/release/Bro Tools.app"
codesign --verify --strict "target/release/Bro Tools.app"
