#!/usr/bin/env bash
# Local development bundle. Run from the repository root on macOS.
set -euo pipefail
test "$(uname -s)" = Darwin
cargo build --release --locked -p brotools
bundle=target/release/Brotools.app/Contents
mkdir -p "$bundle/MacOS" "$bundle/Resources"
install -m755 target/release/brotools "$bundle/MacOS/brotools"
install -m644 packaging/macos/Info.plist "$bundle/Info.plist"
install -m644 LICENSE "$bundle/Resources/LICENSE"
plutil -lint "$bundle/Info.plist"
codesign --force --sign - "target/release/Brotools.app"
codesign --verify --strict "target/release/Brotools.app"
