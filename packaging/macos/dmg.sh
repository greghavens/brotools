#!/usr/bin/env bash
# Build the universal DMG. Run from the repository root on macOS.
# Usage: packaging/macos/dmg.sh. With all five signing secrets set, signs with the
# Developer ID and notarizes. With none, signs ad hoc.
set -euo pipefail
version=$(scripts/version.sh)
signed=$(scripts/all-or-none.sh MACOS_CERTIFICATE MACOS_CERTIFICATE_PASSWORD \
  APPLE_API_KEY APPLE_API_KEY_ID APPLE_API_ISSUER)
packaging/macos/bundle.sh universal
app="target/release/Bro Tools.app"
work=$(mktemp -d)
dmg="target/dist/Bro-Tools-$version-macOS.dmg"
mkdir -p target/dist

notarize() {
  xcrun notarytool submit "$1" --key "$work/notary.p8" --key-id "$APPLE_API_KEY_ID" \
    --issuer "$APPLE_API_ISSUER" --wait --timeout 45m
}

if [ "$signed" = yes ]; then
  keychain="$work/signing.keychain-db"
  password=$(uuidgen)
  listed=$(security list-keychains -d user)
  previous=()
  while IFS= read -r line; do
    [ -z "$line" ] || previous+=("$line")
  done <<< "$(sed 's/^ *"//; s/"$//' <<< "$listed")"
  clean() {
    rm -f "$work/certificate.p12" "$work/notary.p8" || true
    security list-keychains -d user -s ${previous[@]+"${previous[@]}"} || true
    security delete-keychain "$keychain" || true
  }
  trap clean EXIT
  (umask 077
    printf %s "$MACOS_CERTIFICATE" | base64 --decode > "$work/certificate.p12"
    printf %s "$APPLE_API_KEY" | base64 --decode > "$work/notary.p8")
  security create-keychain -p "$password" "$keychain"
  security set-keychain-settings -lut 21600 "$keychain"
  security unlock-keychain -p "$password" "$keychain"
  security import "$work/certificate.p12" -P "$MACOS_CERTIFICATE_PASSWORD" -T /usr/bin/codesign \
    -f pkcs12 -k "$keychain"
  security set-key-partition-list -S apple-tool:,apple: -s -k "$password" "$keychain" > /dev/null
  security list-keychains -d user -s "$keychain" ${previous[@]+"${previous[@]}"}
  identity=$(security find-identity -v -p codesigning "$keychain" |
    awk '/Developer ID Application/ { print $2; exit }')
  test -n "$identity" || { echo "The certificate is not a valid Developer ID Application." >&2; exit 1; }
  # What is inside comes first. Only the helper may load libraries of others.
  codesign --force --options runtime --timestamp --sign "$identity" \
    --entitlements packaging/macos/helper.plist "$app/Contents/MacOS/brotools-plugin-helper"
  codesign --force --options runtime --timestamp --sign "$identity" \
    --entitlements packaging/macos/entitlements.plist "$app"
  codesign --verify --strict "$app"
  # Staple the app too, so it opens without a connection once copied out of the DMG.
  ditto -c -k --keepParent "$app" "$work/app.zip"
  notarize "$work/app.zip"
  xcrun stapler staple "$app"
fi

stage="$work/stage"
mkdir "$stage"
ditto "$app" "$stage/Bro Tools.app"
ln -s /Applications "$stage/Applications"
# Window size and icon places for the usual drag to Applications.
install -m644 packaging/macos/DS_Store "$stage/.DS_Store"
# Runners sometimes hold the new volume for a moment, which fails with "Resource busy".
for attempt in 1 2 3 4 5; do
  if hdiutil create -volname "Bro Tools" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"; then break; fi
  test "$attempt" != 5
  sleep 10
done

if [ "$signed" = yes ]; then
  codesign --force --timestamp --sign "$identity" "$dmg"
  notarize "$dmg"
  xcrun stapler staple "$dmg"
  spctl --assess --type open --context context:primary-signature --verbose "$dmg"
fi
