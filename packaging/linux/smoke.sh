#!/usr/bin/env bash
# Run the AppImage the way a user would. Opens no audio device.
# Usage: packaging/linux/smoke.sh APPIMAGE VERSION [window]
# With window, also opens the app on a hidden display and waits for its window.
set -euo pipefail
image=$(realpath "$1") version=$2
work=$(mktemp -d)
chmod +x "$image"
test "$("$image" --version)" = "Bro Tools $version"
(cd "$work" && "$image" --appimage-extract > /dev/null)
root=$work/squashfs-root
# Alone it only says that Bro Tools has to start it, so it runs here.
("$root/usr/bin/brotools-plugin-helper" 2>&1 < /dev/null || true) | grep -q "only Bro Tools"
test -f "$root/usr/share/mime/packages/brotools.xml"
desk=$root/usr/share/brotools/diginet.py
test -s "$desk" && test ! -x "$desk" || exit 1
if command -v python3 >/dev/null; then
  python3 -I -B "$desk" --help >/dev/null
fi
test -f "$root/$(sed -n 's/^Icon=//p' "$root/brotools.desktop").png"
if [ "${3:-}" = window ]; then
  printf 'pcm.!default { type null }\nctl.!default { type null }\n' > "$work/silent.conf"
  mkdir "$work/state"
  env -u WAYLAND_DISPLAY ALSA_CONFIG_PATH="$work/silent.conf" XDG_STATE_HOME="$work/state" \
    BROTOOLS_CLAP_FOLDERS= \
    LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s '-screen 0 1300x800x24' bash -euc '
    "$1" &
    pid=$!
    trap "kill $pid 2>/dev/null || true" EXIT
    timeout 60 xdotool search --sync --onlyvisible --name "Bro Tools" > /dev/null
    sleep 3
    kill -0 "$pid"' window "$image"
fi
echo "The AppImage runs on $(. /etc/os-release && echo "$PRETTY_NAME")"
