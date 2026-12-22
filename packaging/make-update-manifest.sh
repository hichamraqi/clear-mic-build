#!/usr/bin/env bash
# Build the updater manifest for one exe and sign it when the key is present.
# Usage: make-update-manifest.sh <app-id> <exe-path> <manifest-out>
# app-id: "clear-mic" (Light) or "clear-mic-voice" (Full).
# Env: UPDATE_SIGNING_KEY (PEM, optional - when empty the manifest ships
# unsigned and the signature is added later by the release owner).
set -euo pipefail
app="$1"; exe="$2"; out="$3"
exe_name="$(basename "$exe")"
sha=$(sha256sum "$exe" | cut -d' ' -f1)
size=$(stat -c%s "$exe")
stamp="${BUILD_STAMP:-$(date -u +%Y%m%d-%H%M)-${GITHUB_SHA:-local}}"
url="https://github.com/hichamraqi/clear-mic-build/releases/download/updates/${exe_name}"
printf '{\n  "app": "%s",\n  "build": "%s",\n  "sha256": "%s",\n  "size": %s,\n  "url": "%s"\n}\n' \
  "$app" "$stamp" "$sha" "$size" "$url" > "$out"
echo "manifest $out: app=$app build=$stamp size=$size sha256=$sha"
if [ -n "${UPDATE_SIGNING_KEY:-}" ]; then
  kf="$(mktemp)"
  printf '%s\n' "$UPDATE_SIGNING_KEY" > "$kf"
  openssl pkeyutl -sign -rawin -inkey "$kf" -in "$out" -out "$out.sigbin"
  xxd -p -c 256 "$out.sigbin" | tr -d ' \n' > "$out.sig"
  rm -f "$kf" "$out.sigbin"
  echo "signed: $out.sig"
else
  echo "UPDATE_SIGNING_KEY not set: manifest left unsigned (owner signs at release time)"
fi
