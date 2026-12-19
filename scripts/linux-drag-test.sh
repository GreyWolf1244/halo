#!/usr/bin/env bash
# Drag the pill around on an XFCE-like X11 desktop (Xvfb + xfwm4) and prove
# nothing is left behind on screen. Runs once with xfwm4's compositor on and
# once with it off.
#
# Usage: scripts/linux-drag-test.sh <Halo binary or AppImage> <out-dir> [on|off|both]
# Needs: Xvfb, xfwm4, xdotool, libX11, dbus-run-session, ImageMagick, python3.
#
# For each run it saves:
#   drag-<cm>-0-start.png    pill docked at the bottom, before the drag
#   drag-<cm>-1-during.png   mid-drag (the orb near the top right)
#   drag-<cm>-2-during.png   mid-drag, later (the orb back near the middle)
#   drag-<cm>-3-after.png    0.8 s after letting go (docked on the right edge)
# and checks that every pixel that isn't the plain desktop colour sits inside
# the pill window (or, mid-drag, near the cursor). Trails fail the test.
set -uo pipefail
APP=$(readlink -f "$1"); OUT=$(mkdir -p "$2" && readlink -f "$2"); WHICH="${3:-both}"
export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY
XFWM=${XFWM4:-xfwm4}
BG="#3a6ea5"
W=1280; H=800
fail=0

# A solid desktop. Compositors (xfwm4) paint the root *pixmap*
# (_XROOTPMAP_ID), not the root window's background colour, so set both.
setroot() {
  python3 - "$DISPLAY" "$1" <<'PY'
import ctypes, sys
X = ctypes.CDLL('libX11.so.6')
X.XOpenDisplay.restype = ctypes.c_void_p
for f in ('XDefaultRootWindow', 'XCreatePixmap', 'XInternAtom'): getattr(X, f).restype = ctypes.c_ulong
X.XCreateGC.restype = ctypes.c_void_p
d = ctypes.c_void_p(X.XOpenDisplay(sys.argv[1].encode()))
scr = X.XDefaultScreen(d)
root = ctypes.c_ulong(X.XDefaultRootWindow(d))
w, h, depth = X.XDisplayWidth(d, scr), X.XDisplayHeight(d, scr), X.XDefaultDepth(d, scr)
pix = ctypes.c_ulong(X.XCreatePixmap(d, root, w, h, depth))
gc = ctypes.c_void_p(X.XCreateGC(d, pix, 0, None))
X.XSetForeground(d, gc, ctypes.c_ulong(int(sys.argv[2][1:], 16)))
X.XFillRectangle(d, pix, gc, 0, 0, w, h)
X.XSetWindowBackgroundPixmap(d, root, pix)
X.XClearWindow(d, root)
data = (ctypes.c_ulong * 1)(pix.value)
for name in (b'_XROOTPMAP_ID', b'ESETROOT_PMAP_ID'):
    a = ctypes.c_ulong(X.XInternAtom(d, name, 0))
    X.XChangeProperty(d, root, a, ctypes.c_ulong(20), 32, 0, data, 1)  # XA_PIXMAP, PropModeReplace
X.XSetCloseDownMode(d, 1)  # RetainPermanent: keep the pixmap after we exit
X.XCloseDisplay(d)
PY
}

run() { # cm = on|off
  local cm="$1" disp=":8$([ "$1" = on ] && echo 1 || echo 2)"
  Xvfb "$disp" -screen 0 ${W}x${H}x24 -nolisten tcp >/dev/null 2>&1 &
  local xpid=$!
  export DISPLAY="$disp"
  sleep 1.5
  setroot "$BG"
  local home; home=$(mktemp -d)
  mkdir -p "$home/.local/share/app.halo.dictation"
  echo '{"onboarded":true,"user_name":"Daniel","pill_idle":true,"pill_edge":"bottom","pill_pos":0.5,"reduce_motion":false}' > "$home/.local/share/app.halo.dictation/settings.json"
  HOME="$home" XDG_DATA_HOME="$home/.local/share" XDG_CONFIG_HOME="$home/.config" dbus-run-session -- bash -c "
    $XFWM --compositor=$cm --vblank=off --replace >\"$OUT/drag-$cm-xfwm4.log\" 2>&1 &
    sleep 2
    exec \"$APP\" --minimized" > "$OUT/drag-$cm-halo.log" 2>&1 &
  local apid=$!
  # Wait for the pill.
  local wid=""
  for _ in $(seq 1 60); do
    wid=$(xdotool search --name '^Halo pill$' 2>/dev/null | head -1)
    [ -n "$wid" ] && break
    sleep 1
  done
  sleep 12
  setroot "$BG"  # again, now that the window manager (and its compositor) is up
  sleep 1
  python3 - "$disp" <<'PY' > "$OUT/drag-$cm-cm.txt"
import ctypes, sys
x = ctypes.CDLL('libX11.so.6'); x.XOpenDisplay.restype = ctypes.c_void_p
d = x.XOpenDisplay(sys.argv[1].encode()); x.XInternAtom.restype = ctypes.c_ulong; x.XGetSelectionOwner.restype = ctypes.c_ulong
a = x.XInternAtom(ctypes.c_void_p(d), b'_NET_WM_CM_S0', 0)
print('compositor running' if x.XGetSelectionOwner(ctypes.c_void_p(d), ctypes.c_ulong(a)) else 'no compositor')
PY
  echo "[$cm] $(cat "$OUT/drag-$cm-cm.txt"); pill window: ${wid:-none}"
  grep -E '\[halo\] pill' "$OUT/drag-$cm-halo.log" || true
  import -window root "$OUT/drag-$cm-0-start.png"
  # Where is the pill? The bounding box of everything that isn't desktop.
  local bbox; bbox=$(convert "$OUT/drag-$cm-0-start.png" -fill black -fuzz 4% +opaque "$BG" -fill white -opaque "$BG" -negate -trim -format '%w %h %X %Y' info: | tr -d '+')
  read -r bw bh bx by <<<"$bbox"
  if [ -z "$by" ] || [ "$bw" -le 1 ]; then echo "::error::[$cm] the pill isn't on screen"; fail=1; bw=92; bh=30; bx=$((W / 2 - 46)); by=$((H - 44)); fi
  echo "[$cm] pill at ${bx},${by} ${bw}x${bh}"
  local cx=$((bx + bw / 2)) cy=$((by + bh / 2))
  xdotool mousemove $cx $cy; sleep 0.3
  xdotool mousedown 1; sleep 0.15
  # Up and to the right, in small steps (like a hand).
  local i
  for i in $(seq 1 40); do xdotool mousemove $((cx + i * 10)) $((cy - i * 14)); sleep 0.025; done
  sleep 0.25
  local p1x=$((cx + 400)) p1y=$((cy - 560))
  import -window root "$OUT/drag-$cm-1-during.png"
  # Back down to the middle, then out to the right edge.
  for i in $(seq 1 30); do xdotool mousemove $((p1x - i * 12)) $((p1y + i * 8)); sleep 0.025; done
  sleep 0.25
  local p2x=$((p1x - 360)) p2y=$((p1y + 240))
  import -window root "$OUT/drag-$cm-2-during.png"
  for i in $(seq 1 30); do xdotool mousemove $((p2x + i * 20)) $((p2y)); sleep 0.025; done
  xdotool mousemove $((W - 6)) $p2y; sleep 0.1
  xdotool mouseup 1
  sleep 0.8
  import -window root "$OUT/drag-$cm-3-after.png"
  local geo; geo=$(xdotool getwindowgeometry --shell "$wid" 2>/dev/null | tr '\n' ' ')
  echo "[$cm] pill window after: $geo"
  # Check: pixels that aren't desktop must be inside the expected area.
  python3 - "$OUT" "$cm" "$BG" "$p1x" "$p1y" "$p2x" "$p2y" "$W" <<'PY' || fail=1
import sys, subprocess
out, cm, bg, p1x, p1y, p2x, p2y, W = sys.argv[1], sys.argv[2], sys.argv[3], *map(int, sys.argv[4:9])
bgc = tuple(int(bg[i:i + 2], 16) for i in (1, 3, 5))
def load(name):
    raw = subprocess.run(['convert', f'{out}/{name}', '-depth', '8', 'rgb:-'], capture_output=True).stdout
    w, h = map(int, subprocess.run(['identify', '-format', '%w %h', f'{out}/{name}'], capture_output=True, text=True).stdout.split())
    return w, h, raw
def stray(name, keep):
    w, h, raw = load(name)
    n = 0; box = [w, h, 0, 0]
    for y in range(h):
        row = raw[y * w * 3:(y + 1) * w * 3]
        for x in range(0, w):
            r, g, b = row[x * 3], row[x * 3 + 1], row[x * 3 + 2]
            if abs(r - bgc[0]) + abs(g - bgc[1]) + abs(b - bgc[2]) > 24 and not keep(x, y):
                n += 1; box = [min(box[0], x), min(box[1], y), max(box[2], x), max(box[3], y)]
    return n, box
ok = True
# Mid-drag: only the orb near the cursor may be on screen (generous 90 px).
for name, (px, py) in (('1-during', (p1x, p1y)), ('2-during', (p2x, p2y))):
    n, box = stray(f'drag-{cm}-{name}.png', lambda x, y: abs(x - px) < 90 and abs(y - py) < 90)
    print(f'[{cm}] {name}: {n} stray pixels away from the orb' + (f' (bbox {box})' if n else ''))
    ok &= n < 50
# After letting go: only the pill docked on the right edge may be on screen.
n, box = stray(f'drag-{cm}-3-after.png', lambda x, y: x > W - 110)
print(f'[{cm}] after: {n} stray pixels away from the docked pill' + (f' (bbox {box})' if n else ''))
ok &= n < 50
print(f'[{cm}] ' + ('PASS: no trails' if ok else 'FAIL: the drag left marks on screen'))
sys.exit(0 if ok else 1)
PY
  if grep -qi 'panicked' "$OUT/drag-$cm-halo.log"; then echo "::error::panic ($cm)"; fail=1; fi
  pkill -x "$(basename "$APP" | cut -c1-15)" 2>/dev/null; pkill -x halo 2>/dev/null; kill $apid 2>/dev/null; pkill -x "$(basename "$XFWM")" 2>/dev/null
  sleep 1; kill $xpid 2>/dev/null; sleep 0.5
}

[ "$WHICH" = off ] || run on
[ "$WHICH" = on ] || run off
exit $fail
