#!/usr/bin/env bash
# Refuse a release tag that does not describe the tree it points at.
#
# usage: check-release-tag.sh <tag> [<default-branch>]
#
# The tag is `vX.Y.Z`; the tree is the checked-out one. A release ships code,
# docs and changelog together, so each of them must already say the same
# version before anything is built:
#
#   1. the tag has the `vX.Y.Z` shape;
#   2. `[workspace.package].version` in the root Cargo.toml is X.Y.Z;
#   3. CHANGELOG.md has a `## [X.Y.Z] - DATE — Name` section that is not
#      empty: every release carries a name (docs/internal/overview/releases.md);
#   4. the version badge in README.md names X.Y.Z (nothing derives it);
#   5. the commit is on the default branch, so a tag cut on a stray branch
#      never ships.
#
# Whether the tag already exists, or already has a GitHub release, is the
# caller's question: only it knows whether the tag is about to be created.
set -euo pipefail

tag="${1:?usage: check-release-tag.sh <tag> [<default-branch>]}"
default_branch="${2:-main}"
failures=0

fail() {
  echo "::error::$*" >&2
  failures=$((failures + 1))
}

if [[ ! "$tag" =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]]; then
  echo "::error::'$tag' is not a release tag (vX.Y.Z)" >&2
  exit 1
fi
version="${BASH_REMATCH[1]}"

manifest_version=$(awk '
  /^\[workspace\.package\]/ { in_section = 1; next }
  /^\[/                     { in_section = 0 }
  in_section && /^version[[:space:]]*=/ { gsub(/"/, "", $3); print $3; exit }
' Cargo.toml)
if [ "$manifest_version" != "$version" ]; then
  fail "tag $tag but Cargo.toml [workspace.package].version is '${manifest_version:-unset}'"
fi

if ! grep -q "^## \[$version\]" CHANGELOG.md; then
  fail "CHANGELOG.md has no '## [$version]' section"
else
  body=$(awk -v h="## [$version]" '
    index($0, h) == 1 { in_section = 1; next }
    /^## \[/          { in_section = 0 }
    in_section && NF  { print }
  ' CHANGELOG.md)
  [ -n "$body" ] || fail "the CHANGELOG.md section for $version is empty"
  heading=$(grep -m1 "^## \[$version\]" CHANGELOG.md)
  name=""
  case "$heading" in
    *" — "*) name=${heading#*" — "} ;;
  esac
  [ -n "${name// /}" ] || fail "the CHANGELOG.md heading of $version has no release name: '## [$version] - DATE — Name'"
fi

if ! grep -q "badge/version-$version-" README.md; then
  fail "the version badge in README.md does not name $version"
fi

if git rev-parse --verify --quiet "origin/$default_branch" >/dev/null; then
  if ! git merge-base --is-ancestor HEAD "origin/$default_branch"; then
    fail "$tag is not on $default_branch: merge the release first"
  fi
else
  echo "::warning::origin/$default_branch is not fetched: the branch check is skipped" >&2
fi

if [ "$failures" -gt 0 ]; then
  echo "$tag refused: $failures problem(s) above" >&2
  exit 1
fi
echo "$tag matches Cargo.toml, CHANGELOG.md and README.md"
