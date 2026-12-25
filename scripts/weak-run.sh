#!/usr/bin/env bash
# Run a command as a weak laptop would (CI only): pinned to the first N CPUs
# (taskset) and, when systemd can make a scope, capped to M MB of memory with
# no swap. Falls back to the CPU pin alone if the memory cap isn't available.
#   scripts/weak-run.sh CPUS MEM_MB cmd args...
set -u
cpus=$1; mem=$2; shift 2
list=$(seq -s, 0 $((cpus - 1)))
if [ "${WEAK_MEMCAP_OK:-}" = "" ]; then
  if sudo -n systemd-run --scope --quiet -p MemoryMax=${mem}M -p MemorySwapMax=0 --uid="$(id -u)" --gid="$(id -g)" true 2>/dev/null; then
    export WEAK_MEMCAP_OK=1
  else
    export WEAK_MEMCAP_OK=0
    echo "[weak-run] memory cap unavailable; CPU pin only" >&2
  fi
fi
if [ "$WEAK_MEMCAP_OK" = 1 ]; then
  exec sudo -n --preserve-env systemd-run --scope --quiet -p MemoryMax=${mem}M -p MemorySwapMax=0 --uid="$(id -u)" --gid="$(id -g)" taskset -c "$list" "$@"
else
  exec taskset -c "$list" "$@"
fi
