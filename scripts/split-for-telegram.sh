#!/usr/bin/env bash
# Split a large file into bot-sized parts (default 45 MiB, under the 50 MB
# Bot API upload limit) and write SHA256SUMS.txt for the join side.
# Usage: split-for-telegram.sh FILE [OUTDIR] [PART_MIB]
set -euo pipefail
FILE=$1; OUTDIR=${2:-$(basename "$FILE").parts}; PART_MIB=${3:-45}
mkdir -p "$OUTDIR"
sha256sum "$FILE" | tee "$OUTDIR/SHA256SUMS.txt"
split -b "${PART_MIB}m" -d -a 3 "$FILE" "$OUTDIR/$(basename "$FILE").part"
for p in "$OUTDIR"/*.part*; do sha256sum "$p" >> "$OUTDIR/SHA256SUMS.txt"; done
echo "parts: $(ls "$OUTDIR" | grep -c '\.part') in $OUTDIR"
