#!/usr/bin/env bash
# Sync the PUBLIC mirror (hichamraqi/clear-mic-build) as a SINGLE-COMMIT snapshot.
#
# GUARD - READ BEFORE EDITING:
#   The mirror is PUBLIC. Never push LFS objects, LFS pointers, or anything
#   under voice/models/ to it (voice assets are private, distributed
#   separately, used with the speaker's permission). This script enforces the
#   rule by building the snapshot tree with voice/models/ removed (a
#   README-NOT-IN-BUILD.txt placeholder is added instead) and the LFS rules
#   stripped from .gitattributes. Do not replace this with a raw `git push`
#   of a private branch: that exposes private voice data and full history.
#
# Usage: scripts/sync-mirror.sh <private-ref>   (default: release-local)
set -euo pipefail
ref="${1:-release-local}"
priv="$(cd "$(dirname "$0")/.." && pwd)"
mirror="${MIRROR_DIR:-$HOME/mirror}"
remote="https://github.com/hichamraqi/clear-mic-build.git"
token_file="${MIRROR_TOKEN_FILE:?Set MIRROR_TOKEN_FILE to a file holding a GitHub PAT with push rights to the mirror}"

cd "$mirror"
git fetch -q "$priv" "+$ref:refs/remotes/local/$ref"
src="refs/remotes/local/$ref"

export GIT_INDEX_FILE="$(mktemp -u)"
git read-tree "$src"
git rm -r -q --cached --ignore-unmatch voice/models
# strip LFS rules from .gitattributes (keep the eol rules)
tmpa="$(mktemp)"
git show "$src:.gitattributes" | grep -v 'filter=lfs' > "$tmpa"
blob=$(git hash-object -w "$tmpa")
git update-index --cacheinfo 100644,"$blob",.gitattributes
# placeholder where voice/models was, plus the manifest the full CI job ships
# (hashes and sizes only; no voice bytes, no personal data)
tmpp="$(mktemp)"
cat > "$tmpp" <<'PH'
Voice model files are intentionally absent from this public mirror.
Voice assets are private: they are distributed separately, used with the
speaker's permission, and are not part of the open source. They are added
locally to the final package from verified copies, hash-checked against the
manifest that ships inside the package.
PH
blobp=$(git hash-object -w "$tmpp")
git update-index --add --cacheinfo 100644,"$blobp",voice/models/README-NOT-IN-BUILD.txt
tmpm="$(mktemp)"
git show "$src:voice/models/models-manifest.json" > "$tmpm"
blobm=$(git hash-object -w "$tmpm")
git update-index --add --cacheinfo 100644,"$blobm",voice/models/models-manifest.json
rm -f "$tmpp" "$tmpm"
tree=$(git write-tree)
rm -f "$GIT_INDEX_FILE" "$tmpa" "$tmpp"
unset GIT_INDEX_FILE
snap=$(git commit-tree "$tree" -m "snapshot: Clear Mic source (voice assets distributed separately, not part of the open source)

Squashed single-commit snapshot of the private Clear Mic repo, ref $ref ($(git rev-parse --short "$src")).
Voice models, LFS pointers and history are intentionally excluded; see
scripts/sync-mirror.sh in this snapshot for the rule.")
echo "snapshot commit: $snap"
git -c credential.helper="!f() { echo username=x-access-token; echo password=\"\$(cat \"$token_file\")\"; }; f" \
  push -q -f "$remote" "$snap:refs/heads/main" "$snap:refs/heads/release/3.0.0.5" \
  "$snap:refs/heads/release-voice/light" "$snap:refs/heads/release-voice/package" \
  "$snap:refs/tags/voice-build-test"
echo "mirror updated to clean snapshot $snap"
