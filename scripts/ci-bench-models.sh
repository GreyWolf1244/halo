#!/usr/bin/env bash
# CI only: fetch the models halo-bench needs into DIR (skips what's there).
# Same files and URLs the app downloads (src-tauri/src/models.rs).
set -euo pipefail
dir="$1"
mkdir -p "$dir"
cd "$dir"
get() { [ -s "$2" ] || { echo "Downloading $2"; curl -fsSL --retry 5 --retry-delay 5 "$1" -o "$2.part" && mv "$2.part" "$2"; }; }
if [ ! -f parakeet-tdt-0.6b-v2-int8/encoder.int8.onnx ]; then
  get https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8.tar.bz2 parakeet.tar.bz2
  bzip2 -dc parakeet.tar.bz2 | tar -xf -
  rm -rf parakeet-tdt-0.6b-v2-int8 && mv sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8 parakeet-tdt-0.6b-v2-int8 && rm -f parakeet.tar.bz2
fi
get https://github.com/k2-fsa/sherpa-onnx/releases/download/speaker-recongition-models/3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx 3dspeaker_speech_eres2net_sv_en_voxceleb_16k.onnx
get https://huggingface.co/Qwen/Qwen2.5-0.5B-Instruct-GGUF/resolve/main/qwen2.5-0.5b-instruct-q4_k_m.gguf qwen2.5-0.5b-instruct-q4_k_m.gguf
get https://huggingface.co/Qwen/Qwen2.5-1.5B-Instruct-GGUF/resolve/main/qwen2.5-1.5b-instruct-q4_k_m.gguf qwen2.5-1.5b-instruct-q4_k_m.gguf
ls -la . parakeet-tdt-0.6b-v2-int8
# Since the 2026-12-25 re-upload the encoder's weights live next to it.
[ -f parakeet-tdt-0.6b-v2-int8/encoder.int8.weights ] && echo "Parakeet: new layout (encoder.int8.weights)" || echo "Parakeet: old layout (weights inside encoder.int8.onnx)"
