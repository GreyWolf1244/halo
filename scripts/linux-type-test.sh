#!/usr/bin/env bash
# First-run typing test on an XFCE-like X11 desktop (Xvfb + xfwm4).
#
# Daniel's report (v0.1.2, Manjaro XFCE, X11): on first launch he couldn't type
# into "What should Halo call you?". This launches the app the way a file
# manager does (another window - Thunar there, an xterm here - focused and just
# clicked), with a fresh data folder, and then:
#   1. types straight away, without clicking (the name field is autofocused);
#   2. clicks into the name field and types more.
# Both must land. The field is read back through AT-SPI when it can be, and
# otherwise by comparing screenshots of the field. An xterm gets the same
# typing as a control (proves the keyboard path itself works).
#
# v0.1.2 fails this: the keys reached Halo's window (GDK_DEBUG=events showed
# them) but the page cancelled them - the field's onkeydown handler returned
# false for every key but Enter.
#
# Usage: scripts/linux-type-test.sh <Halo binary or AppImage> <out-dir> [variants]
#   variants: space-separated list of  <compositor on|off>-<launch plain|startup>[-<env>]
#     startup = launched with DESKTOP_STARTUP_ID (what Thunar/exo pass)
#     env     = base | noat (NO_AT_BRIDGE=1) | simpleim (GTK_IM_MODULE=gtk-im-context-simple)
#               | paused (no key grab) | gdkdebug (GDK_DEBUG=events) | nocomp (no WebKit compositing)
#   default: "on-plain on-startup off-plain"
# Typing goes through XTest with the keyboard's own keycodes (TYPER=xdotool
# uses `xdotool type` instead).
# Needs: Xvfb, xfwm4, xdotool, xterm, x11-utils (xprop), dbus-run-session,
#        at-spi2-core, python3-gi + gir1.2-atspi-2.0, python3-xlib, ImageMagick.
set -uo pipefail
APP=$(readlink -f "$1"); OUT=$(mkdir -p "$2" && readlink -f "$2"); VARIANTS="${3:-on-plain on-startup off-plain}"
export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1
unset WAYLAND_DISPLAY
W=1280; H=800
# The name field's inner text area at 1280x800 (fallback when AT-SPI can't place it).
FIELD_X=640; FIELD_Y=526; CROP="470x22+405+515"
fail=0
n=0

T=$(mktemp -d)
# The X server's current time (for a realistic DESKTOP_STARTUP_ID).
cat > "$T/xtime.py" <<'PY'
from Xlib import display, X, Xatom
d = display.Display(); w = d.screen().root.create_window(0, 0, 1, 1, 0, 0, event_mask=X.PropertyChangeMask)
a = d.intern_atom('HALO_TS'); w.change_property(a, Xatom.STRING, 8, b'x'); d.flush()
while True:
    e = d.next_event()
    if e.type == X.PropertyNotify: print(e.time); break
PY
# Does anyone hold an active keyboard grab right now?
cat > "$T/kbgrab.py" <<'PY'
from Xlib import display, X
d = display.Display(); r = d.screen().root
s = r.grab_keyboard(False, X.GrabModeAsync, X.GrabModeAsync, X.CurrentTime)
print({0: 'free', 1: 'GRABBED by another client', 2: 'invalid time', 3: 'not viewable', 4: 'frozen'}.get(s, s))
if s == 0: d.ungrab_keyboard(X.CurrentTime); d.sync()
PY
# Text, focus and screen box of the name field, via AT-SPI. Prints one JSON line.
cat > "$T/probe.py" <<'PY'
import gi, json
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi
res = {'found': False, 'apps': []}
desk = Atspi.get_desktop(0)
seen = 0
def walk(o, depth):
    global seen
    if o is None or depth > 60 or seen > 6000: return None
    seen += 1
    try: role = o.get_role()
    except Exception: return None
    if role in (Atspi.Role.ENTRY, Atspi.Role.TEXT, Atspi.Role.PASSWORD_TEXT):
        try: attrs = o.get_attributes() or {}
        except Exception: attrs = {}
        name = (o.get_name() or '') + ' ' + ' '.join(str(v) for v in attrs.values())
        if 'call you' in name or 'oname' in name:
            return o
    try: n = o.get_child_count()
    except Exception: return None
    for i in range(n):
        try: c = o.get_child_at_index(i)
        except Exception: continue
        r = walk(c, depth + 1)
        if r is not None: return r
    return None
for i in range(desk.get_child_count()):
    app = desk.get_child_at_index(i)
    try: an = (app.get_name() or '')
    except Exception: continue
    res['apps'].append(an)
    f = walk(app, 0)
    if f is not None:
        try: text = Atspi.Text.get_text(f, 0, -1)
        except Exception: text = None
        ext = f.get_extents(Atspi.CoordType.SCREEN)
        res.update({'found': True, 'app': an, 'text': text, 'focused': f.get_state_set().contains(Atspi.StateType.FOCUSED),
                    'box': [ext.x, ext.y, ext.width, ext.height]})
        break
print(json.dumps(res))
PY
# Type text through XTest with the keyboard's own keycodes (no keymap changes).
cat > "$T/xtype.py" <<'PY'
import sys, time
from Xlib import display, X, XK
from Xlib.ext import xtest
d = display.Display()
shift = d.keysym_to_keycode(XK.XK_Shift_L)
for ch in sys.argv[1]:
    name = {' ': 'space', '-': 'minus', '.': 'period'}.get(ch, ch)
    ks = XK.string_to_keysym(name)
    kc = d.keysym_to_keycode(ks)
    up = ch.isupper()
    if kc == 0 and up:
        kc = d.keysym_to_keycode(XK.string_to_keysym(ch.lower()))
    if up: xtest.fake_input(d, X.KeyPress, shift)
    xtest.fake_input(d, X.KeyPress, kc); xtest.fake_input(d, X.KeyRelease, kc)
    if up: xtest.fake_input(d, X.KeyRelease, shift)
    d.sync(); time.sleep(0.08)
PY
# Halo's accessibility tree: roles, names and focus states (first levels).
cat > "$T/atdump.py" <<'PY'
import gi
gi.require_version('Atspi', '2.0')
from gi.repository import Atspi
desk = Atspi.get_desktop(0); out = []
def walk(o, depth):
    if depth > 14 or len(out) > 400: return
    try:
        st = o.get_state_set()
        flags = [n for n, s in (('focused', Atspi.StateType.FOCUSED), ('focusable', Atspi.StateType.FOCUSABLE), ('active', Atspi.StateType.ACTIVE)) if st.contains(s)]
        out.append('  ' * depth + f'{o.get_role_name()} "{(o.get_name() or "")[:40]}" {",".join(flags)}')
        for i in range(min(o.get_child_count(), 30)): walk(o.get_child_at_index(i), depth + 1)
    except Exception as e:
        out.append('  ' * depth + f'<{e.__class__.__name__}>')
for i in range(desk.get_child_count()):
    a = desk.get_child_at_index(i)
    if (a.get_name() or '') == 'halo': walk(a, 0)
print('\n'.join(out))
PY

probe() { timeout 25 python3 "$T/probe.py" 2>>"$OUT/type-probe.err" || echo '{"found": false}'; }
jget() { python3 -c 'import json,sys
try: r=json.loads(sys.argv[1])
except Exception: r={}
v=r.get(sys.argv[2]); print("" if v is None else v)' "$1" "$2"; }
# Pixels that differ between two screenshots inside the field.
fielddiff() { compare -metric AE -fuzz 12% <(convert "$1" -crop "$CROP" +repage png:-) <(convert "$2" -crop "$CROP" +repage png:-) null: 2>&1 | cut -d' ' -f1; }

focusdiag() {
  local tag="$1"
  {
    echo "== $tag"
    local fw; fw=$(xdotool getwindowfocus 2>/dev/null)
    echo "input focus: $fw ($(xdotool getwindowname "$fw" 2>/dev/null))"
    local aw; aw=$(xdotool getactivewindow 2>/dev/null)
    echo "_NET_ACTIVE_WINDOW: $aw ($(xdotool getwindowname "$aw" 2>/dev/null))"
    echo "keyboard: $(timeout 5 python3 "$T/kbgrab.py" 2>&1)"
    for name in '^Halo$' '^Halo pill$'; do
      for wid in $(xdotool search --name "$name" 2>/dev/null); do
        xprop -id "$wid" WM_HINTS >/dev/null 2>&1 || continue
        xprop -id "$wid" WM_HINTS 2>/dev/null | grep -q 'not found' && continue
        echo "-- $name $wid"
        xprop -id "$wid" WM_HINTS WM_PROTOCOLS _NET_WM_USER_TIME _NET_STARTUP_ID _NET_WM_STATE 2>&1 | grep -v 'bitmap\|group leader' | sed 's/^/   /'
      done
    done
  } >> "$OUT/type-diag.txt"
}

run() { # variant: cm-launch[-env]
  local tag="$1"; n=$((n + 1))
  local cm launch envt
  IFS=- read -r cm launch envt <<<"$tag"; envt="${envt:-base}"
  local disp=":9$n"
  Xvfb "$disp" -screen 0 ${W}x${H}x24 -nolisten tcp >/dev/null 2>&1 &
  local xpid=$!
  export DISPLAY="$disp"
  sleep 1.5
  local home; home=$(mktemp -d)
  mkdir -p "$home/.local/share/app.halo.dictation"
  [ "$envt" = paused ] && echo '{"paused":true}' > "$home/.local/share/app.halo.dictation/settings.json"
  [ "$envt" = home ] && echo '{"onboarded":true,"user_name":"Daniel"}' > "$home/.local/share/app.halo.dictation/settings.json"
  local extra=""
  [ "$envt" = noat ] && extra="NO_AT_BRIDGE=1"
  [ "$envt" = simpleim ] && extra="GTK_IM_MODULE=gtk-im-context-simple"
  [ "$envt" = gdkdebug ] && extra="GDK_DEBUG=events"
  [ "$envt" = nocomp ] && extra="WEBKIT_DISABLE_COMPOSITING_MODE=1"
  echo "##### [$tag]" >> "$OUT/type-diag.txt"
  # A fresh data folder (first run, onboarding). AT-SPI needs the session bus.
  HOME="$home" XDG_DATA_HOME="$home/.local/share" XDG_CONFIG_HOME="$home/.config" \
    CM="$cm" LAUNCH="$launch" EXTRA="$extra" T="$T" APP="$APP" LOG="$OUT/type-$tag-xfwm4.log" dbus-run-session -- bash -c '
    xfwm4 --compositor="$CM" --vblank=off --replace >"$LOG" 2>&1 &
    sleep 2
    # The file manager stand-in: focused, clicked (so it has a fresh user time).
    xterm -geometry 60x10+40+40 -title Launcher &
    for _ in $(seq 1 20); do xdotool search --name "^Launcher\$" >/dev/null 2>&1 && break; sleep 0.3; done
    sleep 0.5
    xdotool mousemove 120 80 click 1; sleep 0.4
    if [ "$LAUNCH" = startup ]; then
      export DESKTOP_STARTUP_ID="thunar-$$-ci-halo-0_TIME$(python3 "$T/xtime.py")"
      echo "DESKTOP_STARTUP_ID=$DESKTOP_STARTUP_ID"
    fi
    [ -n "$EXTRA" ] && export "$EXTRA" && echo "env: $EXTRA"
    "$APP" &
    wait $!' > "$OUT/type-$tag-halo.log" 2>&1 &
  local sess=$!
  local wid=""
  for _ in $(seq 1 60); do
    wid=$(xdotool search --name '^Halo$' 2>/dev/null | head -1)
    [ -n "$wid" ] && break
    sleep 1
  done
  # Let the first-run UI load and the welcome page settle.
  sleep 14
  local hpid; hpid=$(pgrep -x halo | head -1)
  local bus=""
  [ -n "$hpid" ] && bus=$(tr '\0' '\n' < /proc/$hpid/environ 2>/dev/null | sed -n 's/^DBUS_SESSION_BUS_ADDRESS=//p' | head -1)
  [ -n "$hpid" ] && tr '\0' '\n' < /proc/$hpid/environ 2>/dev/null | grep -E '^(GTK|GDK|GIO|XMODIFIERS|QT_IM|NO_AT|WEBKIT|APPDIR|LD_LIBRARY)' | sed "s/^/[$tag] env: /"
  export DBUS_SESSION_BUS_ADDRESS="$bus"
  focusdiag "[$tag] after launch"
  import -window root "$OUT/type-$tag-0-launched.png"
  echo "[$tag] halo pid ${hpid:-none}"

  timeout 30 python3 "$T/atdump.py" > "$OUT/type-$tag-atspi.txt" 2>&1
  # 1. Type straight away.
  if [ "${TYPER:-xtest}" = xdotool ]; then xdotool type --delay 80 'Dan'; else python3 "$T/xtype.py" 'Dan'; fi
  sleep 1.5
  import -window root "$OUT/type-$tag-1-typed.png"
  local r1; r1=$(probe)
  local d1; d1=$(fielddiff "$OUT/type-$tag-0-launched.png" "$OUT/type-$tag-1-typed.png")
  echo "[$tag] 1. typed 'Dan' without clicking: AT-SPI $r1; field pixels changed: $d1"
  focusdiag "[$tag] after typing without a click"

  # 2. Click into the field, then type.
  local fx=$FIELD_X fy=$FIELD_Y
  if [ "$(jget "$r1" found)" = True ]; then
    local bx; bx=$(python3 -c 'import json,sys; b=json.loads(sys.argv[1])["box"]; print(b[0]+b[2]//2, b[1]+b[3]//2) if b[2]>0 else print("")' "$r1")
    [ -n "$bx" ] && read -r fx fy <<<"$bx"
  fi
  xdotool mousemove "$fx" "$fy" click 1
  sleep 0.8
  import -window root "$OUT/type-$tag-2a-clicked.png"
  xdotool key End
  if [ "${TYPER:-xtest}" = xdotool ]; then xdotool type --delay 80 'iel Drew'; else python3 "$T/xtype.py" 'iel Drew'; fi
  sleep 1.5
  import -window root "$OUT/type-$tag-2-typed.png"
  local r2; r2=$(probe)
  local d2; d2=$(fielddiff "$OUT/type-$tag-2a-clicked.png" "$OUT/type-$tag-2-typed.png")
  echo "[$tag] 2. clicked the field at $fx,$fy, typed 'iel Drew': AT-SPI $r2; field pixels changed: $d2"
  focusdiag "[$tag] after click + typing"

  # Control: the same typing into the xterm (raise it, click, type).
  local xt; xt=$(xdotool search --name '^Launcher$' 2>/dev/null | head -1)
  if [ -n "$xt" ]; then
    xdotool windowactivate --sync "$xt" 2>/dev/null; xdotool mousemove 120 80 click 1; sleep 0.5
    xdotool type --delay 60 'echo control-ok'; xdotool key Return; sleep 0.8
    import -window root "$OUT/type-$tag-3-xterm.png"
    local xc; xc=$(convert "$OUT/type-$tag-3-xterm.png" -crop 380x140+40+40 +repage -format '%[fx:mean]' info:)
    echo "[$tag] control: typed into the xterm (see type-$tag-3-xterm.png, mean $xc)"
  fi

  # Verdict: AT-SPI text when we have it, else the screenshots.
  local ok1=0 ok2=0
  if [ "$(jget "$r1" found)" = True ]; then
    [ "$(jget "$r1" text)" = "Dan" ] && ok1=1
    [[ "$(jget "$r2" text)" == *"iel Drew" ]] && ok2=1
  else
    # Text replacing the placeholder / added to the field changes hundreds of
    # pixels; a blinking caret changes ~20.
    [ "${d1:-0}" -gt 120 ] 2>/dev/null && ok1=1
    [ "${d2:-0}" -gt 120 ] 2>/dev/null && ok2=1
  fi
  if [ $ok1 = 1 ]; then echo "[$tag] PASS: typing works straight away"; else echo "::error::[$tag] typing without a click didn't reach the name field"; fail=1; fi
  if [ $ok2 = 1 ]; then echo "[$tag] PASS: typing after clicking the field works"; else echo "::error::[$tag] typing after clicking the field didn't land"; fail=1; fi
  if grep -qi 'panicked' "$OUT/type-$tag-halo.log"; then echo "::error::panic ($tag)"; fail=1; fi
  grep -E '^\[halo\]' "$OUT/type-$tag-halo.log" | sed "s/^/[$tag] log: /"
  pkill -x halo 2>/dev/null; pkill -f "$APP" 2>/dev/null; pkill -x xterm 2>/dev/null; pkill -x xfwm4 2>/dev/null
  kill $sess 2>/dev/null; sleep 1; kill $xpid 2>/dev/null; sleep 0.5
  unset DBUS_SESSION_BUS_ADDRESS
}

: > "$OUT/type-diag.txt"
for v in $VARIANTS; do run "$v"; done
cat "$OUT/type-diag.txt"
exit $fail
