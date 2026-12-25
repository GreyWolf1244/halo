#!/usr/bin/env bash
# App-menu entry test on Xfce's menu library (garcon: what the Xfce app menu,
# Whisker Menu and xfce4-appfinder search). Daniel (Manjaro XFCE, X11):
# after double-clicking the AppImage, "halo" found nothing in the app search.
#
# Each case uses a fresh HOME with no XDG_DATA_HOME set (like a real login):
#   plain    AppImage in ~/Downloads, launched once -> garcon lists "Halo"
#            once, its command runs that AppImage, desktop-file-validate ok;
#   moved    the AppImage moved to ~/Apps and renamed, launched again ->
#            still one "Halo", pointing at the new path;
#   gearlever  Gear Lever-style integration (~/AppImages/halo.appimage +
#            ~/.local/share/applications/halo.desktop) -> Halo writes no
#            second entry, garcon lists exactly one "Halo".
# Usage: scripts/linux-menu-test.sh <AppImage> <out-dir>
# Needs: Xvfb, dbus-run-session, libgarcon-1-dev, gcc, desktop-file-utils.
set -uo pipefail
APP=$(readlink -f "$1"); OUT=$(mkdir -p "$2" && readlink -f "$2")
HERE=$(cd "$(dirname "$0")" && pwd)
export APPIMAGE_EXTRACT_AND_RUN=1 NO_CLEANUP=1 XDG_SESSION_TYPE=x11 LIBGL_ALWAYS_SOFTWARE=1 XDG_CURRENT_DESKTOP=XFCE XDG_MENU_PREFIX=xfce-
unset WAYLAND_DISPLAY XDG_DATA_HOME XDG_CONFIG_HOME
gcc "$HERE/xfce-menu/menu-dump.c" $(pkg-config --cflags --libs garcon-1) -o "$OUT/menu-dump" || { echo "::error::cannot build the garcon probe"; exit 1; }
Xvfb :79 -screen 0 1280x800x24 -nolisten tcp >/dev/null 2>&1 &
XPID=$!
export DISPLAY=:79
sleep 2
fail=0

launch() { # home appimage label
  local home="$1" img="$2" label="$3"
  HOME="$home" dbus-run-session -- "$img" > "$OUT/menu-$label.log" 2>&1 &
  local pid=$!
  for i in $(seq 1 60); do
    [ -f "$home/.local/share/app.halo.dictation/launcher.log" ] && grep -q "$(basename "$img")" "$home/.local/share/app.halo.dictation/launcher.log" && break
    sleep 1
  done
  sleep 2
  pkill -x halo 2>/dev/null; kill $pid 2>/dev/null; sleep 2
  echo "-- $label: launcher.log"; cat "$home/.local/share/app.halo.dictation/launcher.log" 2>/dev/null || echo "(none)"
  grep "launcher entry" "$OUT/menu-$label.log" || true
}

menu() { # home label -> prints Halo rows
  HOME="$1" "$OUT/menu-dump" > "$OUT/menu-$2.tsv" 2> "$OUT/menu-$2.err"
  echo "-- $2: garcon sees $(wc -l < "$OUT/menu-$2.tsv") apps; Halo rows:"
  grep -i "^halo	" "$OUT/menu-$2.tsv" || true
}

check_one() { # label expected-substring-in-command
  local n; n=$(grep -ci "^halo	" "$OUT/menu-$1.tsv")
  if [ "$n" != 1 ]; then echo "::error::$1: Xfce menu lists Halo $n times (want 1)"; fail=1; fi
  if ! grep -i "^halo	" "$OUT/menu-$1.tsv" | grep -qF "$2"; then echo "::error::$1: Halo's menu command doesn't run $2"; fail=1; fi
}

# plain
H=$(mktemp -d); mkdir -p "$H/Downloads"; cp "$APP" "$H/Downloads/Halo_test_amd64.AppImage"; chmod +x "$H/Downloads/Halo_test_amd64.AppImage"
launch "$H" "$H/Downloads/Halo_test_amd64.AppImage" plain
ls -la "$H/.local/share/applications" || true
cat "$H/.local/share/applications/app.halo.dictation.desktop" 2>/dev/null
desktop-file-validate "$H/.local/share/applications/app.halo.dictation.desktop" || { echo "::warning::desktop-file-validate complained"; }
menu "$H" plain; check_one plain "$H/Downloads/Halo_test_amd64.AppImage"

# moved (same HOME)
mkdir -p "$H/Apps"; mv "$H/Downloads/Halo_test_amd64.AppImage" "$H/Apps/Halo 0.1.9.AppImage"
launch "$H" "$H/Apps/Halo 0.1.9.AppImage" moved
menu "$H" moved; check_one moved "$H/Apps/Halo 0.1.9.AppImage"

# gearlever
G=$(mktemp -d); mkdir -p "$G/AppImages" "$G/.local/share/applications"
cp "$APP" "$G/AppImages/halo.appimage"; chmod 755 "$G/AppImages/halo.appimage"
cat > "$G/.local/share/applications/halo.desktop" <<DESK
[Desktop Entry]
Type=Application
Name=Halo
Exec=$G/AppImages/halo.appimage %U
Icon=app.halo.dictation
Categories=Utility;
X-AppImage-Version=0.1.9
DESK
launch "$G" "$G/AppImages/halo.appimage" gearlever
ls -la "$G/.local/share/applications"
if [ -f "$G/.local/share/applications/app.halo.dictation.desktop" ]; then echo "::error::gearlever: Halo wrote a second entry"; fail=1; fi
menu "$G" gearlever; check_one gearlever "$G/AppImages/halo.appimage"

kill $XPID 2>/dev/null
[ $fail = 0 ] && echo "menu test: ok"
exit $fail
