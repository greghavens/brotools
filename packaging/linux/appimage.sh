#!/usr/bin/env bash
# Runs inside the base system from packaging/linux/Containerfile. Use build.sh.
set -euo pipefail
version=$(scripts/version.sh)
cargo build --release --locked -p brotools --bin brotools --features "${FEATURES:-}"
cargo build --release --locked -p brotools-plugin-native --bin brotools-plugin-helper
app=$(mktemp -d)/AppDir
share=$app/usr/share
install -Dm755 "$CARGO_TARGET_DIR/release/brotools" "$app/usr/bin/brotools"
install -Dm755 "$CARGO_TARGET_DIR/release/brotools-plugin-helper" "$app/usr/bin/brotools-plugin-helper"
install -Dm644 tools/diginet.py "$share/brotools/diginet.py"
install -Dm755 packaging/linux/AppRun "$app/AppRun"
install -Dm644 packaging/linux/brotools.desktop "$share/applications/brotools.desktop"
install -Dm644 packaging/linux/brotools.xml "$share/mime/packages/brotools.xml"
for size in 16 32 48 64 128 256 512; do
  install -Dm644 "assets/brand/brotools-$size.png" "$share/icons/hicolor/${size}x$size/apps/brotools.png"
done
ln -s usr/share/applications/brotools.desktop "$app/brotools.desktop"
ln -s usr/share/icons/hicolor/256x256/apps/brotools.png "$app/brotools.png"
ln -s brotools.png "$app/.DirIcon"

licenses=$share/doc/brotools
install -Dm644 LICENSE "$licenses/LICENSE"
scripts/notices.sh "$licenses"
# Graphics drivers and glibc always come from the computer. AppRun uses these
# only where the computer has none of its own. The two xkbcommon libraries share
# private data, so they stay in one folder and are never mixed with other versions.
# AlmaLinux leaves out the libxcb license, so this copy is from the 1.13.1 source.
install -Dm644 packaging/linux/libxcb-license.txt "$licenses/libxcb/COPYING"
for lib in libasound.so.2 libwayland-egl.so.1 libX11-xcb.so.1 libXcursor.so.1 \
  libXfixes.so.3 libXi.so.6 libXrandr.so.2 libXrender.so.1 libXext.so.6 libxcb-xkb.so.1 \
  libxkbcommon.so.0 libxkbcommon-x11.so.0; do
  case $lib in *xkb*) folder=xkbcommon ;; *) folder=${lib%%.*} ;; esac
  install -Dm755 "/usr/lib64/$lib" "$app/usr/fallback/$folder/$lib"
  # Some packages keep their license in a sibling built from the same source.
  source=$(rpm -qf --qf '%{SOURCERPM}' "/usr/lib64/$lib")
  rpm -qa --qf '%{SOURCERPM} %{NAME}\n' | awk -v source="$source" '$1 == source { print $2 }' |
    xargs rpm -ql | { grep -E '/(COPYING|LICENSE)[^/]*$' || true; } | while IFS= read -r file; do
      install -Dm644 "$file" "$licenses/${source%-*-*}/$(basename "$file")"
    done
  test -d "$licenses/${source%-*-*}" || { echo "No license text for $lib" >&2; exit 1; }
done
cat >> "$licenses/Third-party licenses.txt" <<'TEXT'

========================================================================
System libraries in usr/fallback
The folders beside this file hold their licenses. They are unmodified files
from AlmaLinux 8, with source code at https://repo.almalinux.org/vault/8/.

AppImage runtime 20251108
MIT license. It contains libfuse (LGPL-2.1), squashfuse (BSD-2-Clause), zlib,
zstd, mimalloc and musl. Source code and licenses are at
https://github.com/AppImage/type2-runtime/tree/20251108.
TEXT

desktop-file-validate "$share/applications/brotools.desktop"
xmllint --noout "$share/mime/packages/brotools.xml"
mkdir -p target/dist
APPIMAGE_EXTRACT_AND_RUN=1 ARCH=x86_64 VERSION=$version /tools/appimagetool --no-appstream \
  --runtime-file /tools/runtime "$app" "target/dist/Bro-Tools-$version-Linux.AppImage"
