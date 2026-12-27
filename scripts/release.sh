#!/usr/bin/env bash
# vexterm release automation.
#
# Usage: scripts/release.sh [--dry-run] [--remote NAME] [--branch NAME]
#                           [--pkgbuild-copy PATH] [--install-bin PATH]
#                           [--no-push] [--skip-tests]
#
# Patch releases only: the next version is the last vX.Y.Z tag with Z+1
# (v0.3.0 -> v0.3.1 -> v0.3.2 -> ...). Updates Cargo.toml + Cargo.lock,
# promotes the CHANGELOG `## Unreleased` section (hard error if missing
# — write release notes there first), runs fmt, clippy and the tests,
# then commits and tags that release commit directly (there is no
# PKGBUILD pin commit: packaging/local/PKGBUILD derives pkgver from
# Cargo.toml and packaging/git/PKGBUILD computes it dynamically), and
# (unless --no-push) pushes branch + tag to --remote (default: origin).
# Optional local conveniences, off unless requested:
#   --pkgbuild-copy PATH   copy packaging/local/PKGBUILD there
#   --install-bin PATH     install target/release/vexterm there
#                          (atomic rename; safe while running)
#
# Tagging triggers .github/workflows/release-package.yml (Arch x86_64 +
# aarch64 packages attached to the GitHub Release). Locally,
# scripts/build-package.sh builds the same package outside CI.
set -euo pipefail

cd "$(dirname "$0")/.."

DRY_RUN=0
REMOTE=origin
BRANCH=main
PKGBUILD_COPY=""
INSTALL_BIN=""
DO_PUSH=1
SKIP_TESTS=0
while [ $# -gt 0 ]; do
  case "$1" in
    --dry-run) DRY_RUN=1 ;;
    --remote) REMOTE=$2; shift ;;
    --branch) BRANCH=$2; shift ;;
    --pkgbuild-copy) PKGBUILD_COPY=$2; shift ;;
    --install-bin) INSTALL_BIN=$2; shift ;;
    --no-push) DO_PUSH=0 ;;
    --skip-tests) SKIP_TESTS=1 ;;
    --patch|--minor|--major)
      echo "error: $1 has been removed; releases are patch-only (Z+1 from the last tag)" >&2
      exit 2 ;;
    *) echo "unknown arg: $1" >&2; exit 2 ;;
  esac
  shift
done

run() { if [ "$DRY_RUN" = 1 ]; then echo "+ $*"; else "$@"; fi; }

# --- next version: last tag's patch + 1 (e.g. v0.3.0 -> 0.3.1) ---
LAST_TAG=$(git tag -l 'v*.*.*' --sort=-v:refname | head -1)
[ -n "$LAST_TAG" ] || { echo "no existing vX.Y.Z tag to bump from" >&2; exit 1; }
BASE="${LAST_TAG#v}"
IFS=. read -r MAJ MIN PAT <<<"$BASE"
NEW="$MAJ.$MIN.$((PAT + 1))"
TAG="v$NEW"
CUR=$(sed -n 's/^version = "\([0-9][0-9.]*\)"/\1/p' Cargo.toml | head -1)
echo "release: $CUR -> $NEW (tag $TAG, from $LAST_TAG, remote=$REMOTE branch=$BRANCH dry_run=$DRY_RUN)"

git rev-parse -q --verify "refs/tags/$TAG" >/dev/null \
  && { echo "tag $TAG already exists" >&2; exit 1; }
if [ -n "$(git status --porcelain)" ]; then
  echo "working tree is dirty; commit or stash first:" >&2
  git status --short >&2
  exit 1
fi
grep -q '^## Unreleased' CHANGELOG.md || {
  echo "CHANGELOG.md: no '## Unreleased' section — add release notes there first" >&2
  exit 1
}

# --- tests BEFORE tagging/pushing (never tag untested code) ---
if [ "$SKIP_TESTS" = 0 ]; then
  if [ "$DRY_RUN" = 1 ]; then
    echo "+ cargo fmt --all --check && cargo clippy --locked --all-targets -- -D warnings && cargo test --locked"
  else
    cargo fmt --all -- --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
    if command -v makepkg >/dev/null 2>&1; then
      (cd packaging/local && makepkg --printsrcinfo >/dev/null)
      (cd packaging/git && makepkg --printsrcinfo >/dev/null)
    fi
  fi
else
  echo "warning: --skip-tests; tagging untested code" >&2
fi

# --- Cargo.toml + lock ---
run sed -i -E "s/^version = \"$CUR\"/version = \"$NEW\"/" Cargo.toml
run cargo update -w -q

# --- VCS PKGBUILD: refresh the static initial pkgver ---
# packaging/local/PKGBUILD derives pkgver from Cargo.toml; the VCS
# package recomputes its pkgver in pkgver(), but keep its initial value
# in step with the release for clarity.
run sed -i -E "s/^pkgver=.*/pkgver=$NEW/" packaging/git/PKGBUILD

# --- CHANGELOG: promote Unreleased ---
run sed -i "s/^## Unreleased/## $NEW (tag \`v$NEW\`)/" CHANGELOG.md

# --- release commit ---
MSG="Release $NEW"
if [ "$DRY_RUN" = 1 ]; then
  echo "+ git commit -m \"$MSG\" (Cargo.toml Cargo.lock CHANGELOG.md packaging/git/PKGBUILD)"
else
  git add Cargo.toml Cargo.lock CHANGELOG.md packaging/git/PKGBUILD
  VEXTERM_SKIP_HOOK=1 git commit -q -m "$MSG"
fi

# --- tag the release commit ---
run git tag -a "$TAG" -m "vexterm $TAG"

# --- optional local conveniences (explicit opt-in only) ---
if [ -n "$PKGBUILD_COPY" ]; then
  if [ "$DRY_RUN" = 1 ]; then
    echo "+ cp packaging/local/PKGBUILD $PKGBUILD_COPY"
  else
    mkdir -p "$(dirname "$PKGBUILD_COPY")"
    cp packaging/local/PKGBUILD "$PKGBUILD_COPY"
    echo "copied packaging/local/PKGBUILD -> $PKGBUILD_COPY"
  fi
fi
if [ -n "$INSTALL_BIN" ]; then
  if [ "$DRY_RUN" = 1 ]; then
    echo "+ cargo build --locked --release && install ${CARGO_TARGET_DIR:-target}/release/vexterm -> $INSTALL_BIN (atomic)"
  else
    cargo build --locked --release -q
    target_dir="${CARGO_TARGET_DIR:-target}"
    built="$target_dir/release/vexterm"
    built_version="$("$built" --version 2>/dev/null || true)"
    if [ "$built_version" != "vexterm $NEW" ]; then
      echo "error: $built reports '$built_version', expected 'vexterm $NEW' (stale target dir?)" >&2
      exit 1
    fi
    mkdir -p "$(dirname "$INSTALL_BIN")"
    tmp="${INSTALL_BIN}.tmp.$$"
    if ! { cp "$built" "$tmp" && chmod +x "$tmp" && mv -f "$tmp" "$INSTALL_BIN"; }; then
      rm -f "$tmp"
      exit 1
    fi
    echo "installed $INSTALL_BIN: $("$INSTALL_BIN" --version)"
  fi
fi

# --- push ---
if [ "$DO_PUSH" = 0 ]; then
  echo "not pushing (--no-push); tag $TAG is local at $(git rev-parse HEAD)"
elif [ "$DRY_RUN" = 1 ]; then
  echo "+ git push --atomic $REMOTE $BRANCH $TAG"
else
  git push --atomic "$REMOTE" "$BRANCH" "$TAG"
fi
echo "released $TAG at $(git rev-parse HEAD)"
