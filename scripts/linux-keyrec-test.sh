#!/usr/bin/env bash
# Settings > Hold-to-talk key > Change, on an XFCE-like X11 desktop (Xvfb + xfwm4).
#
# Daniel's report (v0.1.3, Windows): recording a new key only worked when the
# Halo window was NOT focused. Same flow on X11: a real click on "Change"
# (found through AT-SPI), then a key, with Halo's window in front and with
# another window (an xterm) in front. settings.json must hold the new key.
# Esc must cancel recording and the key must stay; Left Alt alone must record.
#
# Usage: scripts/linux-keyrec-test.sh <Halo binary or AppImage> <out-dir>
# Needs: Xvfb, xfwm4, xdotool, xterm, dbus-run-session, at-spi2-core,
#        python3-gi + gir1.2-atspi-2.0, python3-xlib, ImageMagick.
set -uo pipefail
APP=$(readlink -f "$1"); OUT=$(mkdir -p "$2" && readlink -f "$2")
export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY
fail=0
T=$(mktemp -d)

# Screen box of a button by its accessible name, via AT-SPI. Prints "x y" or nothing.
cat > "$T/find.py" <<'PY'
import gi, sys
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi
want = sys.argv[1]; seen = [0]
def walk(o, d):
    if o is None or d > 60 or seen[0] > 8000: return None
    seen[0] += 1
    try:
        if o.get_role() == Atspi.Role.PUSH_BUTTON and (o.get_name() or '').strip() == want: return o
        n = o.get_child_count()
    except Exception: return None
    for i in range(n):
        try: r = walk(o.get_child_at_index(i), d + 1)
        except Exception: r = None
        if r is not None: return r
    return None
desk = Atspi.get_desktop(0)
for i in range(desk.get_child_count()):
    a = desk.get_child_at_index(i)
    if (a.get_name() or '') != 'halo': continue
    b = walk(a, 0)
    if b is not None:
        e = b.get_extents(Atspi.CoordType.SCREEN)
        if e.width > 0: print(e.x + e.width // 2, e.y + e.height // 2)
        break
PY
# Press and release one key by keysym name through XTest.
cat > "$T/xkey.py" <<'PY'
import sys, time
from Xlib import display, X, XK
from Xlib.ext import xtest
d = display.Display(); kc = d.keysym_to_keycode(XK.string_to_keysym(sys.argv[1]))
xtest.fake_input(d, X.KeyPress, kc); d.sync(); time.sleep(0.08)
xtest.fake_input(d, X.KeyRelease, kc); d.sync()
PY

disp=":77"
Xvfb "$disp" -screen 0 1280x800x24 -nolisten tcp >/dev/null 2>&1 &
xpid=$!
export DISPLAY="$disp"
sleep 1.5
home=$(mktemp -d)
data="$home/.local/share/app.halo.dictation"
mkdir -p "$data"
echo '{"onboarded":true,"user_name":"CI","hotkey_vk":165,"hotkey_mods":0}' > "$data/settings.json"
HOME="$home" XDG_DATA_HOME="$home/.local/share" XDG_CONFIG_HOME="$home/.config" APP="$APP" HALO_START_PAGE=settings \
  dbus-run-session -- bash -c '
    xfwm4 --compositor=on --vblank=off --replace >/dev/null 2>&1 &
    sleep 2
    xterm -geometry 60x10+40+600 -title Other &
    "$APP" &
    wait $!' > "$OUT/keyrec-halo.log" 2>&1 &
sess=$!
for _ in $(seq 1 60); do xdotool search --name '^Halo$' >/dev/null 2>&1 && break; sleep 1; done
sleep 14
hpid=$(pgrep -x halo | head -1)
export DBUS_SESSION_BUS_ADDRESS=$(tr '\0' '\n' < /proc/$hpid/environ 2>/dev/null | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p' | head -1)
vk() { python3 -c 'import json,sys; print(json.load(open(sys.argv[1])).get("hotkey_vk"))' "$data/settings.json"; }
change() {
  local xy; xy=$(timeout 30 python3 "$T/find.py" Change 2>>"$OUT/keyrec-atspi.err")
  [ -z "$xy" ] && xy="1180 300" && echo "(AT-SPI didn't place Change; clicking $xy)"
  # shellcheck disable=SC2086
  xdotool mousemove $xy click 1; sleep 0.8
}
check() { # want label
  local got; got=$(vk)
  if [ "$got" = "$1" ]; then echo "PASS: $2 (hotkey_vk $got)"; else echo "::error::FAIL: $2 (hotkey_vk $got, wanted $1)"; fail=1; fi
}
active() { xdotool getwindowname "$(xdotool getactivewindow 2>/dev/null)" 2>/dev/null; }
import -window root "$OUT/keyrec-0-settings.png"

# A: Halo in front, F8.
hw=$(xdotool search --name '^Halo$' | head -1); xdotool windowactivate --sync "$hw" 2>/dev/null; sleep 0.5
change; echo "active window: $(active)"
python3 "$T/xkey.py" F8; sleep 1.5
import -window root "$OUT/keyrec-1-focused-f8.png"
check 119 "records F8 with Halo's window in front"
# B: Left Alt alone, Halo in front.
change; python3 "$T/xkey.py" Alt_L; sleep 1.5
check 164 "records Left Alt with Halo's window in front"
# C: Esc cancels (then F9 must not be recorded).
change; python3 "$T/xkey.py" Escape; sleep 1; python3 "$T/xkey.py" F9; sleep 1.2
import -window root "$OUT/keyrec-2-esc.png"
check 164 "Esc cancels recording"
# D: another window in front, F9.
change
ow=$(xdotool search --name '^Other$' | head -1); xdotool windowactivate --sync "$ow" 2>/dev/null; xdotool mousemove 200 650 click 1; sleep 0.6
echo "active window: $(active)"
python3 "$T/xkey.py" F9; sleep 1.5
import -window root "$OUT/keyrec-3-other-f9.png"
check 120 "records F9 with another window in front"
if grep -qi panicked "$OUT/keyrec-halo.log"; then echo "::error::panic"; fail=1; fi
grep -E '^\[halo\]' "$OUT/keyrec-halo.log" | head -20
pkill -x halo 2>/dev/null; pkill -f "$APP" 2>/dev/null; pkill -x xterm 2>/dev/null; pkill -x xfwm4 2>/dev/null
kill $sess 2>/dev/null; sleep 1; kill $xpid 2>/dev/null
exit $fail
