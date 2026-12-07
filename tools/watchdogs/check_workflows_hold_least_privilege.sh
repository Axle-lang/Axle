#!/usr/bin/env bash
# check_workflows_hold_least_privilege.sh
#
# A workflow holds the least privilege its jobs need, and never lets an
# attacker-chosen string reach a shell as source text.
#
# 1. A workflow-level `permissions:` block never grants `contents: write`.
#    Every job inherits it, so a job that only builds or measures would hold a
#    token able to push; the one job that publishes declares its own block.
# 2. `${{ github.ref_name }}` and `${{ github.head_ref }}` never appear inside
#    a `run:` script. The expression is substituted into the script text
#    before bash reads it, so a branch name carrying `$(...)` runs. The value
#    goes through `env:` and the script reads the variable.
# 3. A `run:` script never fetches a package at run time (`npx`, `pnpm dlx`,
#    `yarn dlx`). Such a package is outside the lockfile, so a republished
#    version runs with whatever credentials the step holds; a tool is a
#    dependency in `package.json` and runs through `pnpm exec`.
#
# Scanned: `.github/workflows/*.yml`. Not scanned: this suite's own fixtures.
set -euo pipefail

ROOT="${1:-$(pwd)}"
status=0

shopt -s nullglob
files=("$ROOT"/.github/workflows/*.yml)
if [ "${#files[@]}" -eq 0 ]; then
  echo "check_workflows_hold_least_privilege: FAIL — no workflow under ${ROOT}/.github/workflows"
  exit 1
fi

for f in "${files[@]}"; do
  rel="${f#"$ROOT"/}"
  hits=$(awk '
    function indent_of(s) { match(s, /^ */); return RLENGTH }
    /^permissions:/ { in_perm = 1; next }
    /^[^ #]/        { in_perm = 0 }
    in_perm && /^[ ]+contents:[ ]*write/ {
      printf "%s:%d: workflow-level `contents: write` is inherited by every job\n", FILENAME, NR
    }
    {
      line = $0
      if (match(line, /^[ ]*(- )?run:[ ]*[|>][-+]?[ ]*$/)) {
        in_run = 1; run_indent = indent_of(line) + ((line ~ /^[ ]*- /) ? 2 : 0); next
      }
      if (in_run && line !~ /^[ ]*$/ && indent_of(line) <= run_indent) in_run = 0
      inline_run = (line ~ /^[ ]*(- )?run:[ ]*[^|> ]/)
      if ((in_run || inline_run) && line ~ /\$\{\{[ ]*github\.(ref_name|head_ref)[ ]*\}\}/) {
        printf "%s:%d: `${{ github.ref_name }}` / `${{ github.head_ref }}` inside a run script; pass it through env:\n", FILENAME, NR
      }
      if ((in_run || inline_run) && line ~ /(^|[^[:alnum:]_.-])(npx|(pnpm|yarn)[ ]+dlx)([^[:alnum:]_-]|$)/) {
        printf "%s:%d: a package fetched at run time (npx / dlx); declare it in package.json and run it with pnpm exec\n", FILENAME, NR
      }
    }
  ' "$f")
  if [ -n "$hits" ]; then
    echo "$hits" | sed "s|${ROOT}/||"
    status=1
  fi
done

if [ "$status" -ne 0 ]; then
  echo "check_workflows_hold_least_privilege: FAIL"
  exit 1
fi
echo "check_workflows_hold_least_privilege: OK"
