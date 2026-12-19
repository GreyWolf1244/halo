#!/usr/bin/env bash
# Repack Tauri's AppDir into the AppImage we ship:
#  - add gtk-layer-shell (loaded at runtime for the pill on KDE/wlroots Wayland);
#  - drop the bundled libwayland-* so the host's match its Mesa/EGL (Arch/Manjaro);
#  - build with the current appimagetool, whose static runtime needs no libfuse2
#    on the host (Manjaro ships fuse3, not always fuse2).
# Usage: scripts/linux-repack.sh <version> <out-dir>
set -euo pipefail
VERSION="$1"; OUT="$2"
BUNDLE=src-tauri/target/release/bundle/appimage
APPDIR=$(ls -d "$BUNDLE"/*.AppDir | head -1)
[ -d "$APPDIR" ] || { echo "no AppDir in $BUNDLE"; exit 1; }
echo "AppDir: $APPDIR"
LIB="$APPDIR/usr/lib"
mkdir -p "$LIB"
LS=$(ldconfig -p | awk '/libgtk-layer-shell.so.0 /{print $NF; exit}')
[ -n "$LS" ] && cp -L "$LS" "$LIB/libgtk-layer-shell.so.0" && echo "added $LS"
find "$APPDIR" -name 'libwayland-*.so*' -print -delete || true
echo "--- bundled libraries"
find "$APPDIR/usr/lib" -maxdepth 2 -name '*.so*' -printf '%f\n' | sort | tr '\n' ' '; echo
test -f "$LIB/libgtk-layer-shell.so.0"
mkdir -p "$OUT"
TOOL=/tmp/appimagetool
if [ ! -x "$TOOL" ]; then
  curl -fsSL -o "$TOOL" https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage
  chmod +x "$TOOL"
fi
OUTFILE="$OUT/Halo_${VERSION}_amd64.AppImage"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream "$APPDIR" "$OUTFILE"
chmod +x "$OUTFILE"
ls -la "$OUTFILE"
