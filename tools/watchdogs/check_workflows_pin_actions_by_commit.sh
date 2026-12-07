#!/usr/bin/env bash
# check_workflows_pin_actions_by_commit.sh
#
# Every external action a workflow or a composite action calls is named by a
# full commit SHA, and `.github/dependabot.yml` keeps the pins moving.
#
# A tag is a name the publisher can move: re-pointed at a new commit, it runs
# in this repository's jobs with their token, and the release jobs hold
# `contents: write` and the signing and Cloudflare secrets. A commit SHA
# cannot be moved; the trailing `# <tag>` comment says which release it is,
# and the dependabot entry proposes each move as a reviewed pull request.
#
# A local action (`uses: ./.github/...`) is this tree, not a fetched one.
#
# Scanned: `.github/workflows/*.yml` and `.github/actions/*/action.yml`.
# Not scanned: this suite's own fixtures.
set -euo pipefail

ROOT="${1:-$(pwd)}"
status=0

shopt -s nullglob
files=("$ROOT"/.github/workflows/*.yml "$ROOT"/.github/actions/*/action.yml)
if [ "${#files[@]}" -eq 0 ]; then
  echo "check_workflows_pin_actions_by_commit: FAIL — no workflow under ${ROOT}/.github"
  exit 1
fi

for f in "${files[@]}"; do
  hits=$(grep -nE '^[[:space:]]*(-[[:space:]]+)?uses:[[:space:]]*[^[:space:]#]+' "$f" \
    | grep -vE 'uses:[[:space:]]*\./' \
    | grep -vE 'uses:[[:space:]]*[^[:space:]@]+@[0-9a-f]{40}([[:space:]]|$)' || true)
  if [ -n "$hits" ]; then
    echo "$hits" | sed "s|^|${f#"$ROOT"/}:|; s|:\([0-9]*\):.*uses:[[:space:]]*|:\1: not pinned to a commit SHA: |"
    status=1
  fi
done

if ! grep -qE 'package-ecosystem:[[:space:]]*"?github-actions"?' "$ROOT/.github/dependabot.yml" 2>/dev/null; then
  echo ".github/dependabot.yml: no github-actions ecosystem, so nothing proposes a move of the pins"
  status=1
fi

if [ "$status" -ne 0 ]; then
  echo "check_workflows_pin_actions_by_commit: FAIL"
  exit 1
fi
echo "check_workflows_pin_actions_by_commit: OK"
