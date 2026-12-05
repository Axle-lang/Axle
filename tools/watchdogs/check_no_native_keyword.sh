#!/usr/bin/env bash
# check_no_native_keyword.sh
#
# Tripwire: no `.axle` source spells the C boundary `native fn` /
# `native struct` / `native class`. The one spelling is `extern "<abi>"`,
# in every position — a call that crosses to the other side, a layout
# that came from there, and (in type position) a pointer to a function
# living there.
#
# The parser already refuses the retired spelling with a message naming
# the replacement, so a source carrying it does not build. This gate is
# the tree-level statement of the same rule: it catches the spelling in
# sources no build path happens to compile — an `examples/` demo
# nobody ran this week, a doc snippet copied into a sample — where the
# compiler's refusal would surface only when someone eventually tried.
#
# Two directories are deliberately out of scope. `tests/samples/
# compile_fail/` is where the parser's refusal is *tested*, so the
# spelling there is the fixture, not a regression. And this suite's own
# `fixtures/` must be able to plant what it asks the gate to reject.
set -euo pipefail

# `$1` is the REPO ROOT, as it is for every gate in this folder — the scan
# paths are derived here. See `check_no_raw_ptr_outside_unsafe.sh` for why
# taking `$1` as a scan directory instead is the failure a fixture catches:
# it looks identical from the repo root and passes its own must-reject case.
ROOT="${1:-$(pwd)}"

# `native` followed by the declaration keyword it used to qualify. Anchored
# on a word boundary either side so prose about the `native/` Rust
# directory — which keeps that name, and should — is not a hit.
PATTERN='(^|[^A-Za-z_])native[ \t]+(fn|struct|class)([^A-Za-z0-9_]|$)'

# Both exclusions are anchored at `$ROOT`, not written as `*/tools/…`.
# The harness hands each gate an ABSOLUTE fixture root, so an unanchored
# `*/tools/watchdogs/fixtures/*` matches the must-reject fixture's own path
# and drops every file in it — the gate then reports OK over a directory
# written to be rejected, and its green means "scanned nothing".
# An agent worktree under `.claude/worktrees/` is a second checkout of the
# repository, fixtures included: scanning it rejects the tree for files that
# are not part of it.
hits=$(
  find "$ROOT" -name '*.axle' \
    -not -path "${ROOT}/tools/watchdogs/fixtures/*" \
    -not -path "${ROOT}/.claude/worktrees/*" \
    -not -path "${ROOT}/tests/samples/compile_fail/*" \
    -print0 \
  | xargs -0 -r grep -nHE "$PATTERN" || true
)

# The parser reads a newline as whitespace, so the retired spelling may also be
# split: `native` ending one line and `fn` / `struct` / `class` opening the
# next. A line comment is not code, so a prose line that happens to end in the
# word does not pair with the declaration below it.
split_hits=$(
  find "$ROOT" -name '*.axle' \
    -not -path "${ROOT}/tools/watchdogs/fixtures/*" \
    -not -path "${ROOT}/.claude/worktrees/*" \
    -not -path "${ROOT}/tests/samples/compile_fail/*" \
    -print0 \
  | xargs -0 -r awk '
      FNR == 1 { previous = "" }
      {
        code = $0
        sub(/\/\/.*$/, "", code)
        if (previous ~ /(^|[^A-Za-z_])native[[:space:]]*$/ &&
            code ~ /^[[:space:]]*(fn|struct|class)([^A-Za-z0-9_]|$)/) {
          print FILENAME ":" FNR ": native<newline>" $0
        }
        previous = code
      }' || true
)
hits="${hits}${split_hits}"

if [ -n "$hits" ]; then
  echo "$hits" >&2
  echo "FAIL: the retired \`native\` spelling of the C boundary is still in the tree (see above)." >&2
  echo "      Write \`extern \"C\" fn\` / \`extern \"C\" struct\` / \`extern \"C\" class\`." >&2
  exit 1
fi
echo "OK: every C-boundary declaration is spelled \`extern \"<abi>\"\`."
