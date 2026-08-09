#!/usr/bin/env bash
# check_no_raw_ptr_outside_unsafe.sh
#
# Tripwire: every raw-pointer cast (`… as ptr` / `… as ptr<T>`) in the
# stdlib `.axle` surface must sit inside an `unsafe { … }` block. The
# sema gate (E0707, see CONVENTIONS / the unsafe checks) is the
# authoritative, mechanical enforcement — a leaked raw cast fails the
# stdlib build. This watchdog is the cheap grep-level early-warning that
# the confinement property still holds, so a regression surfaces in CI
# before the toolchain even runs.
#
# `as ptr` is the reliable greppable signal (the FFI seam); pointer
# dereference is left to the sema gate, which can tell `*p` from `a * b`.
set -euo pipefail

# `$1` is the REPO ROOT, as it is for every gate in this folder — the scan
# path is appended here. Taking `$1` as the scan directory instead would look
# equivalent from the repo root and break the fixture convention silently: a
# fixture laid out the documented way
# (`fixtures/<gate>/bad/crates/5-stdlib/axle_stdlib/axle/…`) would be scanned
# at its top level, match nothing, and the gate would pass its own
# must-reject case. It would also sweep `tests/samples/compile_fail/`, whose
# violations are deliberate.
ROOT="${1:-$(pwd)}"
root="${ROOT}/crates/5-stdlib/axle_stdlib/axle"
status=0

while IFS= read -r -d '' f; do
  awk -v file="$f" '
    BEGIN { depth = 0; unsafe_at = -1; bad = 0; in_block = 0 }
    {
      line = $0
      # Strip comments before any scanning so neither prose (a stray brace
      # or the words "as ptr" in a doc) nor a "*" operator can perturb the
      # brace-depth count. Block comments are tracked across lines; a single
      # crude "from the first * to EOL" cut would eat the "{" off a line like
      # `while ((v >> (n * 4)) & m) {` and unbalance the depth.
      if (in_block) {
        if (line ~ /\*\//) { sub(/^.*\*\//, "", line); in_block = 0 }
        else { next }
      }
      gsub(/\/\*([^*]|\*[^\/])*\*\//, "", line)   # inline /* … */ pairs
      if (line ~ /\/\*/) { sub(/\/\*.*$/, "", line); in_block = 1 }
      sub(/\/\/.*/, "", line)                      # // line comment

      # A raw cast on this line counts as confined if either an enclosing
      # unsafe block is already open, or this very line opens one.
      in_unsafe = (unsafe_at >= 0) || (line ~ /(^|[^A-Za-z_])unsafe([^A-Za-z_]|$)/)

      if (!in_unsafe && line ~ /as[ \t]+ptr/) {
        printf("%s:%d:%s\n", file, NR, $0)
        bad = 1
      }

      # Track brace depth + the depth at which an unsafe block opened.
      o = gsub(/\{/, "{", line)
      c = gsub(/\}/, "}", line)
      if (unsafe_at < 0 && line ~ /(^|[^A-Za-z_])unsafe([^A-Za-z_]|$)/) {
        unsafe_at = depth
      }
      depth += o - c
      if (unsafe_at >= 0 && depth <= unsafe_at) { unsafe_at = -1 }
    }
    END { exit bad }
  ' "$f" || status=1
done < <(find "$root" -name '*.axle' -print0)

if [ "$status" -ne 0 ]; then
  echo "FAIL: raw \`as ptr\` cast found outside an unsafe block (see above)." >&2
  echo "      Wrap it in \`unsafe { … }\` or route it through a safe bridge." >&2
  exit 1
fi
echo "OK: every \`as ptr\` cast in the stdlib surface is confined to unsafe."
