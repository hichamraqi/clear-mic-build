#!/usr/bin/env bash
# Writes the payload list for `payload-pack` (one line: path-inside-payload|file-on-disk).
# Run from the repo root with Git LFS files pulled. Needs: ENGINE_ASSETS (dir with the shared graphs for both profiles)
# and ORT_DLL (official onnxruntime.dll that matches the ort crate). Fails loudly when something is missing.
set -euo pipefail
: "${ENGINE_ASSETS:?set ENGINE_ASSETS to the engine asset dir}" "${ORT_DLL:?set ORT_DLL to onnxruntime.dll}"
out="${1:-payload-list.txt}"; : > "$out"
add() { [ -f "$2" ] || { echo "missing $2" >&2; exit 1; }; echo "$1|$2" >> "$out"; }
# Voices: Hicham's two profiles and the six open VCTK voices. Weights must be real files, not LFS pointers.
for d in voice/models/hicham-quality voice/models/hicham-fast voice/models/open-*; do
  [ -d "$d" ] || continue
  n=$(basename "$d")
  for f in "$d"/*; do
    [ -f "$f" ] || continue
    case "$f" in *.gitattributes|*/README.md) continue;; esac
    if head -c 60 "$f" | grep -q "git-lfs.github.com/spec"; then echo "LFS pointer, not real file: $f" >&2; exit 1; fi
    add "voices/$n/$(basename "$f")" "$f"
  done
done
# Shared engine graphs (full: contentvec fp32 + .data, rmvpe + .data, mel basis; fast: contentvec int8)
for f in "$ENGINE_ASSETS"/*; do [ -f "$f" ] && add "engine/$(basename "$f")" "$f"; done
add runtime/onnxruntime.dll "$ORT_DLL"
# Licences and notices of everything shipped
for f in voice/licenses/*; do [ -f "$f" ] && add "NOTICES/$(basename "$f")" "$f"; done
for n in LICENSE-rvc.txt LICENSE-rmvpe.txt LICENSE-contentvec.txt LICENSE-onnxruntime.txt VCTK-NOTICE.txt; do [ -f "voice/licenses/$n" ] || { echo "missing licence $n" >&2; exit 1; }; done
add NOTICES/ENGINE-ONNX.md voice/ENGINE-ONNX.md
add NOTICES/OPEN-VOICE-SOURCES.md voice/OPEN-VOICE-SOURCES.md
add NOTICES/VOICE-PACK.md voice/VOICE-PACK.md
echo "wrote $out ($(wc -l < "$out") files)"
