#!/usr/bin/env bash
# Build the Arch package locally (same flow CI uses in containers).
#
# Usage: scripts/build-package.sh [--output-dir DIR]
#
# Verifies PKGBUILD pkgver against the newest vX.Y.Z tag, builds with
# makepkg in a scratch copy (the worktree stays clean), and prints the
# resulting .pkg.tar.zst path. Output defaults to ./dist.
set -euo pipefail

cd "$(dirname "$0")/.."
OUT="${1:-dist}"
[ "${1:-}" = "--output-dir" ] && OUT="${2:?--output-dir needs a path}"

TAG=$(git tag -l 'v*.*.*' --sort=-v:refname | head -1)
PKGVER=$(bash -c 'source PKGBUILD; echo "$pkgver"')
if [ -n "$TAG" ] && [ "v$PKGVER" != "$TAG" ]; then
  echo "warning: PKGBUILD pkgver=$PKGVER but latest tag is $TAG — building anyway" >&2
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
cp -a . "$WORK/src"
# makepkg needs a clean tree; drop build caches from the copy.
rm -rf "$WORK/src/target" "$WORK/src/.git"

(
  cd "$WORK/src"
  makepkg --noconfirm --clean --syncdeps --log
)

mkdir -p "$OUT"
cp -v "$WORK"/src/*.pkg.tar.zst "$OUT/" 2>/dev/null \
  || { echo "no package produced in $WORK/src" >&2; ls "$WORK/src"; exit 1; }
cp PKGBUILD "$OUT/"
echo "package ready in $OUT/:"
ls -la "$OUT"
