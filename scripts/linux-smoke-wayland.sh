#!/usr/bin/env bash
# Launch the AppImage under a headless wlroots compositor (sway) to exercise the
# native Wayland path and the layer-shell pill; screenshot with grim.
# Usage: scripts/linux-smoke-wayland.sh <AppImage> <out-dir> <label>
set -uo pipefail
APP=$(readlink -f "$1"); OUT=$(readlink -f "$2"); LABEL="$3"
mkdir -p "$OUT"
export XDG_RUNTIME_DIR=$(mktemp -d); chmod 700 "$XDG_RUNTIME_DIR"
export WLR_BACKENDS=headless WLR_LIBINPUT_NO_DEVICES=1 WLR_RENDERER=pixman
printf 'output HEADLESS-1 resolution 1440x900\ndefault_border none\n' > "$XDG_RUNTIME_DIR/sway.cfg"
sway -c "$XDG_RUNTIME_DIR/sway.cfg" > "$OUT/linux-$LABEL-sway.log" 2>&1 &
SPID=$!
for i in $(seq 1 50); do ls "$XDG_RUNTIME_DIR"/wayland-* >/dev/null 2>&1 && break; sleep 0.2; done
export WAYLAND_DISPLAY=$(basename $(ls "$XDG_RUNTIME_DIR"/wayland-? | head -1))
export XDG_SESSION_TYPE=wayland XDG_CURRENT_DESKTOP=sway
unset DISPLAY
export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 LIBGL_ALWAYS_SOFTWARE=1
home=$(mktemp -d); mkdir -p "$home/.local/share/app.halo.dictation"
echo '{"onboarded":true,"user_name":"Daniel"}' > "$home/.local/share/app.halo.dictation/settings.json"
HOME="$home" XDG_DATA_HOME="$home/.local/share" XDG_CONFIG_HOME="$home/.config" dbus-run-session -- "$APP" > "$OUT/linux-$LABEL-wayland.log" 2>&1 &
PID=$!
sleep 40
grim "$OUT/linux-$LABEL-wayland.png" || echo "grim failed"
fail=0
kill -0 $PID 2>/dev/null || { echo "::error::Halo exited early on Wayland"; fail=1; }
swaymsg -t get_tree > "$OUT/linux-$LABEL-wayland-tree.json" 2>/dev/null || true
pkill -x halo; kill $PID $SPID 2>/dev/null
grep -i 'panicked' "$OUT/linux-$LABEL-wayland.log" && fail=1
grep -i 'layer' "$OUT/linux-$LABEL-wayland.log" || true
sed -n '1,40p' "$OUT/linux-$LABEL-wayland.log"
if [ -f "$OUT/linux-$LABEL-wayland.png" ]; then
  sd=$(convert "$OUT/linux-$LABEL-wayland.png" -colorspace gray -format '%[fx:standard_deviation]' info:); echo "wayland stddev $sd"
  awk -v s="$sd" 'BEGIN{exit !(s>0.02)}' || { echo "::error::Wayland screenshot looks blank"; fail=1; }
fi
exit $fail
