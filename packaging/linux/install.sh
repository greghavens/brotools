#!/usr/bin/env bash
# Install for the current user from an unpacked release folder.
set -euo pipefail
cd "$(dirname "$0")"
data=${XDG_DATA_HOME:-$HOME/.local/share}
bin=$HOME/.local/bin
install -Dm755 brotools "$bin/brotools"
install -Dm644 brotools.png "$data/icons/hicolor/256x256/apps/brotools.png"
mkdir -p "$data/applications"
# Desktop entries quote the program and escape these characters twice.
quoted=
for ((i = 0; i < ${#bin}; i++)); do
  c=${bin:i:1}
  case $c in
    \\) quoted+='\\\\' ;;
    '"' | '`' | '$') quoted+="\\\\$c" ;;
    %) quoted+=%% ;;
    *) quoted+=$c ;;
  esac
done
while IFS= read -r line; do
  case $line in
    Exec=brotools*) printf 'Exec="%s/brotools"%s\n' "$quoted" "${line#Exec=brotools}" ;;
    *) printf '%s\n' "$line" ;;
  esac
done < brotools.desktop > "$data/applications/brotools.desktop"
echo "Installed. Start Bro Tools from your app menu or run $bin/brotools"
