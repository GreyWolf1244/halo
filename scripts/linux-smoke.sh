#!/usr/bin/env bash
# Launch the AppImage on a headless X server, screenshot it, check it drew.
# Usage: scripts/linux-smoke.sh <AppImage> <out-dir> <label>
# Needs: Xvfb, dbus-run-session, ImageMagick (import/convert/identify).
set -uo pipefail
APP=$(readlink -f "$1"); OUT=$(readlink -f "$2"); LABEL="$3"
mkdir -p "$OUT"
export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1
export XDG_SESSION_TYPE=x11
unset WAYLAND_DISPLAY
export LIBGL_ALWAYS_SOFTWARE=1
Xvfb :77 -screen 0 1440x900x24 -nolisten tcp >/dev/null 2>&1 &
XPID=$!
export DISPLAY=:77
sleep 2
fail=0

shot() { # name page settings-json
  local name="$1" page="$2" settings="$3"
  local home; home=$(mktemp -d)
  mkdir -p "$home/.local/share/app.halo.dictation"
  [ -n "$settings" ] && echo "$settings" > "$home/.local/share/app.halo.dictation/settings.json"
  HOME="$home" HALO_START_PAGE="$page" XDG_DATA_HOME="$home/.local/share" XDG_CONFIG_HOME="$home/.config" \
    dbus-run-session -- "$APP" > "$OUT/linux-$LABEL-$name.log" 2>&1 &
  local pid=$!
  sleep 35
  import -window root "$OUT/linux-$LABEL-$name.png"
  if ! kill -0 $pid 2>/dev/null; then echo "::error::Halo exited early ($name)"; fail=1; fi
  pkill -x halo 2>/dev/null; kill $pid 2>/dev/null; sleep 2
  local sd; sd=$(convert "$OUT/linux-$LABEL-$name.png" -colorspace gray -format '%[fx:standard_deviation]' info:)
  echo "$name: screenshot stddev $sd"
  awk -v s="$sd" 'BEGIN{exit !(s>0.02)}' || { echo "::error::screenshot looks blank ($name)"; fail=1; }
  if grep -qi 'panicked' "$OUT/linux-$LABEL-$name.log"; then echo "::error::panic ($name)"; fail=1; fi
  [ "$name" = "home" ] && { test -f "$home/.local/share/applications/app.halo.dictation.desktop" && echo "launcher entry installed" || echo "no launcher entry"; }
  sed -n '1,40p' "$OUT/linux-$LABEL-$name.log"
}

shot onboarding "" ""
shot home "" '{"onboarded":true,"user_name":"Daniel"}'
shot settings "settings" '{"onboarded":true,"user_name":"Daniel"}'
kill $XPID 2>/dev/null
exit $fail
