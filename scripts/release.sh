#!/usr/bin/env bash
# vexterm release automation.
#
# Usage: scripts/release.sh [--patch|--minor|--major] [--dry-run]
#
# Bumps the version (patch by default), updates Cargo.toml + Cargo.lock,
# PKGBUILD (pkgver, pkgrel=1, _commit pin), and CHANGELOG.md, commits,
# tags vX.Y.Z, pushes branch + tag, refreshes ~/bin/vexterm, and syncs
# the PKGBUILD copy in ~/Downloads/Rust/vexterm/.
#
# A post-commit hook (scripts/git-hooks/post-commit) keeps _commit
# pinned to HEAD and bumps pkgrel on every ordinary commit, so the
# PKGBUILD is never stale between releases. Install it with:
#   git config core.hooksPath scripts/git-hooks
set -euo pipefail

cd "$(dirname "$0")/.."

BUMP=patch
DRY_RUN=0
for arg in "$@"; do
  case "$arg" in
    --patch) BUMP=patch ;;
    --minor) BUMP=minor ;;
    --major) BUMP=major ;;
    --dry-run) DRY_RUN=1 ;;
    *) echo "unknown arg: $arg" >&2; exit 2 ;;
  esac
done

run() { if [ "$DRY_RUN" = 1 ]; then echo "+ $*"; else "$@"; fi; }

# --- current version from Cargo.toml ---
CUR=$(sed -n 's/^version = "\([0-9][0-9.]*\)"/\1/p' Cargo.toml | head -1)
[ -n "$CUR" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
IFS=. read -r MAJ MIN PAT <<<"$CUR"
case "$BUMP" in
  patch) PAT=$((PAT + 1)) ;;
  minor) MIN=$((MIN + 1)); PAT=0 ;;
  major) MAJ=$((MAJ + 1)); MIN=0; PAT=0 ;;
esac
NEW="$MAJ.$MIN.$PAT"
TAG="v$NEW"
echo "release: $CUR -> $NEW (tag $TAG, bump=$BUMP, dry_run=$DRY_RUN)"

git rev-parse -q --verify "refs/tags/$TAG" >/dev/null \
  && { echo "tag $TAG already exists" >&2; exit 1; }
if [ -n "$(git status --porcelain)" ]; then
  echo "working tree is dirty; commit or stash first:" >&2
  git status --short >&2
  exit 1
fi

# --- Cargo.toml + lock ---
run sed -i -E "s/^version = \"$CUR\"/version = \"$NEW\"/" Cargo.toml
run cargo update -w -q

# --- PKGBUILD: pkgver/pkgrel (pin after commit) ---
run sed -i -E "s/^pkgver=.*/pkgver=$NEW/; s/^pkgrel=.*/pkgrel=1/" PKGBUILD

# --- CHANGELOG: promote Unreleased ---
if grep -q '^## Unreleased' CHANGELOG.md; then
  run sed -i "s/^## Unreleased/## $NEW/" CHANGELOG.md
else
  echo "CHANGELOG.md: no '## Unreleased' section to promote" >&2
fi

# --- commit + tag ---
MSG="Release $NEW"
if [ "$DRY_RUN" = 1 ]; then
  echo "+ git commit -m \"$MSG\" (Cargo.toml Cargo.lock PKGBUILD CHANGELOG.md)"
  echo "+ git tag -a $TAG -m \"vexterm $TAG\""
else
  git add Cargo.toml Cargo.lock PKGBUILD CHANGELOG.md
  git commit -q -m "$MSG"
  git tag -a "$TAG" -m "vexterm $TAG"
fi

# --- pin _commit to the release commit (separate commit, like before) ---
PIN=$(git rev-parse HEAD)
run sed -i "s/^_commit=.*/_commit=$PIN/" PKGBUILD
if [ "$DRY_RUN" = 1 ]; then
  echo "+ git commit -m \"PKGBUILD: pin _commit to $NEW release commit\""
else
  git add PKGBUILD
  git commit -q -m "PKGBUILD: pin _commit to $NEW release commit"
fi

# --- packaging copy + local binary ---
if [ "$DRY_RUN" = 0 ]; then
  mkdir -p "$HOME/Downloads/Rust/vexterm"
  cp PKGBUILD "$HOME/Downloads/Rust/vexterm/PKGBUILD"
  echo "synced ~/Downloads/Rust/vexterm/PKGBUILD"
  if cargo build --locked --release -q 2>/dev/null; then
    cp target/release/vexterm "$HOME/bin/vexterm.tmp-new" \
      && chmod +x "$HOME/bin/vexterm.tmp-new" \
      && mv "$HOME/bin/vexterm.tmp-new" "$HOME/bin/vexterm" \
      && echo "refreshed ~/bin/vexterm: $("$HOME/bin/vexterm" --version)"
  else
    echo "warning: cargo build failed; ~/bin/vexterm not refreshed" >&2
  fi
fi

# --- push ---
if [ "$DRY_RUN" = 1 ]; then
  echo "+ git push origin main $TAG"
else
  git push origin main "$TAG"
fi
echo "released $TAG at $(git rev-parse HEAD)"
