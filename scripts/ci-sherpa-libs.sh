#!/usr/bin/env bash
# CI only. Download sherpa-onnx's prebuilt static libraries to a folder outside
# target/ and point sherpa-onnx-sys at it with SHERPA_ONNX_LIB_DIR.
#
# Why: left alone, sherpa-onnx-sys's build script unpacks the libs into
# target/sherpa-onnx-prebuilt/ and records that path in its cached build-script
# output. Swatinem/rust-cache prunes every non-profile folder under target/
# before saving, so a restored cache has the build-script output but an empty
# sherpa-onnx-prebuilt/. Whenever the sherpa-onnx-sys rlib then has to be
# rebuilt (any partial cache match, e.g. a new dependency), rustc can't find
# the libs: "could not find native static library `sherpa-onnx-c-api`".
# The env var also triggers rerun-if-env-changed, so the build script re-runs.
#
# Usage: scripts/ci-sherpa-libs.sh <archive-suffix> [manifest]
#   linux-x64-static-lib | win-x64-static-MT-Release-lib
#   manifest defaults to src-tauri/Cargo.toml (the bench job passes crates/halo-engine/Cargo.toml)
set -euo pipefail
suffix="$1"
manifest="${2:-src-tauri/Cargo.toml}"
lock="$(dirname "$manifest")/Cargo.lock"
# The version cargo resolves for this build (src-tauri/Cargo.lock is not committed,
# so resolve it here; the build then uses this lockfile).
[ -f "$lock" ] || cargo generate-lockfile --manifest-path "$manifest"
pkgid="$(cargo pkgid --manifest-path "$manifest" sherpa-onnx-sys)"
version="${pkgid##*[@#]}"
echo "sherpa-onnx-sys $version ($pkgid)"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+ ]] || { echo "could not read the sherpa-onnx-sys version" >&2; exit 1; }
stem="sherpa-onnx-v${version}-${suffix}"
root="${RUNNER_TEMP:-/tmp}"
# Windows runners give D:\a\_temp; Git Bash's tar wants /d/a/_temp.
if command -v cygpath >/dev/null 2>&1; then root="$(cygpath -u "$root")"; fi
root="$root/sherpa-onnx"
mkdir -p "$root"
if [ ! -d "$root/$stem/lib" ]; then
  url="https://github.com/k2-fsa/sherpa-onnx/releases/download/v${version}/${stem}.tar.bz2"
  echo "Downloading $url"
  curl -fsSL --retry 5 --retry-delay 5 "$url" -o "$root/$stem.tar.bz2"
  (cd "$root" && bzip2 -dc "$stem.tar.bz2" | tar -xf -)
  rm -f "$root/$stem.tar.bz2"
fi
libdir="$root/$stem/lib"
ls "$libdir" | grep -q 'sherpa-onnx-c-api' || { echo "no sherpa-onnx-c-api in $libdir" >&2; ls -la "$libdir" >&2; exit 1; }
if command -v cygpath >/dev/null 2>&1; then libdir="$(cygpath -w "$libdir")"; fi
echo "SHERPA_ONNX_LIB_DIR=$libdir" >> "$GITHUB_ENV"
echo "SHERPA_ONNX_LIB_DIR=$libdir"
