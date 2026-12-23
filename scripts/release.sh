#!/usr/bin/env bash
# vexterm release automation.
#
# Usage: scripts/release.sh [--dry-run] [--remote NAME] [--branch NAME]
#                           [--pkgbuild-copy PATH] [--install-bin PATH]
#                           [--no-push] [--skip-tests]
#
# Patch releases only: the next version is the last vX.Y.Z tag with Z+1
# (v0.3.0 -> v0.3.1 -> v0.3.2 -> ...). Updates Cargo.toml + Cargo.lock,
# PKGBUILD (pkgver, pkgrel=1, _commit pin), promotes the CHANGELOG
# `## Unreleased` section (hard error if missing — write release
# notes there first), runs fmt, clippy and the tests, then commits,
# pins _commit to that release commit, tags the PIN commit (so the
# tagged PKGBUILD builds the released source), and (unless --no-push) pushes branch + tag to --remote (default:
# origin). Optional local conveniences, off unless requested:
#   --pkgbuild-copy PATH   copy PKGBUILD there after pinning
#   --install-bin PATH     install target/release/vexterm there
#                          (atomic rename; safe while running)
#
# Tagging triggers .github/workflows/release-package.yml (Arch x86_64 +
# aarch64 packages attached to the GitHub Release). Locally,
# scripts/build-package.sh builds the same package outside CI.
#
# A post-commit hook (scripts/git-hooks/post-commit) keeps _commit
# pinned to HEAD and bumps pkgrel on every ordinary commit. Known
# limitation: _commit always lags by one commit — a commit cannot
# contain its own hash — which is why this script pins in a separate
# follow-up commit. Install the hook with:
#   git config core.hooksPath scripts/git-hooks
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
    echo "+ cargo fmt --check && cargo clippy && cargo test --locked"
  else
    cargo fmt --all -- --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked
  fi
else
  echo "warning: --skip-tests; tagging untested code" >&2
fi

# --- Cargo.toml + lock ---
run sed -i -E "s/^version = \"$CUR\"/version = \"$NEW\"/" Cargo.toml
run cargo update -w -q

# --- PKGBUILD: pkgver/pkgrel (pin after commit) ---
run sed -i -E "s/^pkgver=.*/pkgver=$NEW/; s/^pkgrel=.*/pkgrel=1/" PKGBUILD

# --- CHANGELOG: promote Unreleased ---
run sed -i "s/^## Unreleased/## $NEW (tag \`v$NEW\`)/" CHANGELOG.md

# --- release commit ---
# The post-commit hook is skipped here: this script does its own pin.
MSG="Release $NEW"
if [ "$DRY_RUN" = 1 ]; then
  echo "+ git commit -m \"$MSG\" (Cargo.toml Cargo.lock PKGBUILD CHANGELOG.md)"
else
  git add Cargo.toml Cargo.lock PKGBUILD CHANGELOG.md
  VEXTERM_SKIP_HOOK=1 git commit -q -m "$MSG"
fi

# --- pin _commit to the release commit (separate commit, like before) ---
PIN=$(git rev-parse HEAD)
run sed -i "s/^_commit=.*/_commit=$PIN/" PKGBUILD
if [ "$DRY_RUN" = 1 ]; then
  echo "+ git commit -m \"PKGBUILD: pin _commit to $NEW release commit\""
else
  git add PKGBUILD
  VEXTERM_SKIP_HOOK=1 git commit -q -m "PKGBUILD: pin _commit to $NEW release commit"
fi

# --- tag the pin commit ---
# A commit cannot contain its own hash, so the release commit still
# carries the previous pin. Only the pin commit's PKGBUILD points at
# the released source, so that is what CI must check out.
run git tag -a "$TAG" -m "vexterm $TAG"

# --- optional local conveniences (explicit opt-in only) ---
if [ -n "$PKGBUILD_COPY" ]; then
  if [ "$DRY_RUN" = 1 ]; then
    echo "+ cp PKGBUILD $PKGBUILD_COPY"
  else
    mkdir -p "$(dirname "$PKGBUILD_COPY")"
    cp PKGBUILD "$PKGBUILD_COPY"
    echo "copied PKGBUILD -> $PKGBUILD_COPY"
  fi
fi
if [ -n "$INSTALL_BIN" ]; then
  if [ "$DRY_RUN" = 1 ]; then
    echo "+ cargo build --locked --release && install target/release/vexterm -> $INSTALL_BIN (atomic)"
  else
    cargo build --locked --release -q
    tmp="$INSTALL_BIN.tmp-new"
    cp target/release/vexterm "$tmp" && chmod +x "$tmp" && mv "$tmp" "$INSTALL_BIN"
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
