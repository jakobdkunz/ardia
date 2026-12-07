#!/usr/bin/env bash
# Rebase this fork onto the newest upstream commit whose macOS engine is published.
#   scripts/custom/update.sh           fetch, rebase main, print the result
#   scripts/custom/update.sh --base    only print the base commit it would use
set -euo pipefail
cd "$(git rev-parse --show-toplevel)"

git fetch -q upstream main

published() {
  local key
  key="$(engine/engine-key.sh --platform macos "$1" 2>/dev/null)" || return 1
  git show "upstream/main:packages/ardiacore/prebuilt-engines.tsv" | grep -q "^$key"
}

base=""
newer=""
for commit in $(git rev-list --max-count=50 upstream/main -- engine apps/browser/assets/offline-game apps/browser/assets/offline-game-pipeline); do
  if published "$commit"; then
    if [ -z "$newer" ]; then
      base="$(git rev-parse upstream/main)"
    else
      base="$(git rev-parse "$newer^")"
    fi
    break
  fi
  newer="$commit"
done

[ -n "$base" ] || { echo "update: no published engine among the last 50 engine changes" >&2; exit 1; }

if [ "${1:-}" = --base ]; then
  echo "$base"
  exit 0
fi

current="$(git merge-base main upstream/main)"
if [ "$current" = "$base" ]; then
  echo "update: already on $(git log -1 --format='%h %s' "$base")"
  exit 0
fi
git rebase --onto "$base" "$current" main
echo "update: now on $(git log -1 --format='%h %cd %s' --date=short "$base")"
echo "update: push with: git push --force-with-lease origin main"
