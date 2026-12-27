#!/usr/bin/env bash
# Build the Arch package locally (same flow CI uses in containers).
#
# Usage: scripts/build-package.sh [--output-dir DIR]
#
# Builds packaging/local/PKGBUILD (which packages the local source tree)
# from a scratch copy so the worktree stays clean, verifies its derived
# pkgver against the newest vX.Y.Z tag, and copies the resulting
# .pkg.tar.* plus PKGBUILD to the output directory (default: ./dist).
set -euo pipefail

cd "$(dirname "$0")/.."
OUT="dist"
if [ "${1:-}" = "--output-dir" ]; then
  OUT="${2:?--output-dir needs a path}"
elif [ $# -gt 0 ]; then
  OUT="$1"
fi

PKGVER=$(cd packaging/local && bash -c 'source PKGBUILD; echo "$pkgver"')
TAG=$(git tag -l 'v*.*.*' --sort=-v:refname | head -1)
if [ -n "$TAG" ] && [ "v$PKGVER" != "$TAG" ]; then
  echo "warning: packaging/local/PKGBUILD pkgver=$PKGVER but latest tag is $TAG — building anyway" >&2
fi

WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
cp -a . "$WORK/src"
# makepkg needs a clean tree; drop build caches from the copy.
rm -rf "$WORK/src/target" "$WORK/src/.git" "$WORK/src/dist" "$WORK/src/packaging/local/src" "$WORK/src/packaging/local/pkg"
mkdir -p "$WORK/pkgdest" "$OUT"

(
  cd "$WORK/src/packaging/local"
  PKGDEST="$WORK/pkgdest" makepkg --noconfirm --clean --syncdeps --log
)

shopt -s nullglob
packages=("$WORK"/pkgdest/*.pkg.tar.*)
if [ ${#packages[@]} -eq 0 ]; then
  echo "no package produced in $WORK/pkgdest" >&2
  exit 1
fi
cp -v "${packages[@]}" "$OUT/"
cp packaging/local/PKGBUILD "$OUT/PKGBUILD"
echo "package ready in $OUT/:"
ls -la "$OUT"
