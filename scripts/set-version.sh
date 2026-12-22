#!/bin/sh
# Final-merge helper: sets the release name everywhere it appears. Usage: scripts/set-version.sh 3.0.0.5
# Run once, in the final merge commit only (see DECISIONS.md D-08), then run the full test suite.
set -eu
v="${1:?version like 3.0.0.5}"
cd "$(dirname "$0")/.."
# Cargo accepts only three numbers, so Cargo.toml gets the first three; the four-part name is the BUILD id and status text.
cv=$(echo "$v" | cut -d. -f1-3)
sed -i "s/^version = \".*\"/version = \"$cv\"/" app/Cargo.toml
sed -i "s/pub const BUILD:&str=\"[^\"]*\";/pub const BUILD:\&str=\"$v\";/" app/src/performance.rs
sed -i "s/Build v33-stable\./Build $v./" app/src/bin/win/mod.rs
git grep -n "v33-stable" -- . ':!DECISIONS.md' || echo "no old build id left"
