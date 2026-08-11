#!/usr/bin/env bash
# Reject production code that follows an inline test module.
#
# This gate exists to keep the OTHER gates honest. Every line-scanning
# watchdog (`check_no_unwrap`, `check_no_panic_family`, `check_no_dummy_span`,
# `check_no_temporal_marker`, `check_file_lengths`, …) decides what is
# production through `lib/test_boundary.sh`. That helper now reports test
# *regions* rather than one boundary, so a mid-file test module no longer hides
# what follows it — but `check_file_lengths.sh` still measures production as
# "everything above the first region", because a file must not be charged for
# the tests at its end.
#
# That reading is only true when the test module is the file's last item. When
# it is not, the effect is silent and total: `instantiate/fuse_entries.rs`
# shipped a `#[cfg(test)] mod tests` at line 122 with 650 more lines of
# production code beneath it, and the length gate measured it at 121 lines
# against a cap it was ~320 lines over. Green because blind, not because clean
# — the same failure mode `check_no_burst_builder.sh` had.
#
# So the rule is structural rather than stylistic: put the test module last,
# and the length gate's reading becomes true by construction.
#
# What counts as production after a region: a top-level item declaration
# (`fn` / `struct` / `enum` / `impl` / `trait` / `const` / `static` / `type` /
# `mod` / `use` / `unsafe` / `async` / `extern`) in column 0 that is outside
# every test region. Items nested inside a module are indented, so column 0 is
# what separates "a new top-level item after the tests" from "the body of the
# test module".

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGETS=("${ROOT}/crates")

# Echo `file:line:content` for each top-level item of <file> that sits outside
# every test region but *after* one of them.
#
# The regions come from `test_region_lines`, so this gate and the scanners agree
# on what is test code by construction — including its raw-string handling,
# without which a test module embedding Axle source closes at that source's own
# column-0 brace and the rest of the module reads as production.
items_after_a_region() {
    local file="$1" regions
    regions=$(test_region_lines "$file")
    [[ -z "$regions" ]] && return 0
    awk -v f="$file" -v spec="$regions" '
        BEGIN {
            n = split(spec, rows, "\n")
            for (i = 1; i <= n; i++) {
                split(rows[i], p, " ")
                start[i] = p[1] + 0
                end[i] = p[2] + 0
            }
        }
        {
            after = 0
            for (i = 1; i <= n; i++) {
                if (NR >= start[i] && NR <= end[i]) next
                if (NR > end[i]) after = 1
            }
            if (!after) next
            # POSIX awk has no word-boundary escape, so the word end is spelled
            # out: an item keyword is followed by whitespace, "!", "<" or "(",
            # never by a letter.
            if ($0 ~ /^(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?(fn|struct|enum|impl|trait|const|static|type|mod|use|unsafe|async|extern)[[:space:]!<(]/) {
                printf "%s:%d:%s\n", f, NR, $0
            }
        }
    ' "$file"
}

hits=""
while IFS= read -r file; do
    case "$file" in
        */tests.rs | *_tests.rs | */src/tests/* | */tests/*) continue ;;
    esac
    found=$(items_after_a_region "$file")
    [[ -n "$found" ]] && hits+="${found}"$'\n'
done < <(find "${TARGETS[@]}" -name '*.rs' -type f 2>/dev/null | sort)

hits=${hits%$'\n'}

if [[ -n "$hits" ]]; then
    echo "Production code found AFTER an inline test module:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "check_file_lengths.sh measures production as everything above the first"
    echo "test module, so these lines are not counted against the 450-line cap."
    echo "Move the test module to the end of the file."
    exit 1
fi

echo "OK: every inline test module is the last item in its file."
