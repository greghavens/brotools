#!/usr/bin/env bash
# Build the Windows installer. Run in Git Bash with ISCC set to Inno Setup's ISCC.exe.
# Usage: packaging/windows/build.sh. Set FEATURES to turn on cargo features. With all
# six signing secrets set, signs with packaging/windows/sign.ps1. With none, does not.
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(scripts/version.sh)
signed=$(scripts/all-or-none.sh AZURE_TENANT_ID AZURE_CLIENT_ID AZURE_CLIENT_SECRET \
  AZURE_SIGNING_ENDPOINT AZURE_SIGNING_ACCOUNT AZURE_SIGNING_PROFILE)
target=x86_64-pc-windows-msvc
stage=target/dist/windows
# Build the C runtime in, so nobody needs the Visual C++ redistributable.
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --locked -p brotools --bins --target "$target" --features "${FEATURES:-}"
RUSTFLAGS="-C target-feature=+crt-static" \
  cargo build --release --locked -p brotools-plugin-native --bin brotools-plugin-helper --target "$target"
mkdir -p "$stage"
cp "target/$target/release/brotools.exe" "$stage/brotools.exe"
cp "target/$target/release/studio.exe" "$stage/Bro Tools.exe"
cp "target/$target/release/brotools-plugin-helper.exe" "$stage/brotools-plugin-helper.exe"
cp LICENSE "$stage/License.txt"
scripts/notices.sh "$stage" "$target"
options=("/DVersion=$version" "/DNumeric=${version%%[-+]*}")
if [ "$signed" = yes ]; then
  for file in "$stage/brotools.exe" "$stage/brotools-plugin-helper.exe" "$stage/Bro Tools.exe"; do
    pwsh -NoProfile -File packaging/windows/sign.ps1 "$file"
  done
  # Inno Setup signs the installer and the uninstaller through this command.
  options+=(/DSign "/Ssign=pwsh -NoProfile -File \$q$(cygpath -w "$PWD/packaging/windows/sign.ps1")\$q \$f")
fi
# Git Bash would otherwise rewrite the options as paths.
MSYS2_ARG_CONV_EXCL='*' "$ISCC" "${options[@]}" 'packaging\windows\brotools.iss'
