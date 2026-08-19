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
#
# Two passes over the tree, not two processes per file: `test_regions_bulk`
# answers "where are the test regions" for every file at once, and one awk reads
# that answer back while scanning for items.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGETS=("${ROOT}/crates")

mapfile -t FILES < <(
    find "${TARGETS[@]}" -name '*.rs' -type f 2>/dev/null \
        -not -path '*/tests/*' -not -name 'tests.rs' -not -name '*_tests.rs' \
        | sort
)

if ((${#FILES[@]} == 0)); then
    echo "OK: every inline test module is the last item in its file."
    exit 0
fi

REGIONS=$(mktemp)
trap 'rm -f "$REGIONS"' EXIT
test_regions_bulk "${FILES[@]}" >"$REGIONS"

# One awk over every file, with the regions loaded up front and keyed by name.
# `after` means "this line sits below a region that has already closed".
hits=$(printf '%s\0' "${FILES[@]}" | xargs -0 awk -v regfile="$REGIONS" '
    BEGIN {
        FS = "\t"
        while ((getline row < regfile) > 0) {
            split(row, p, "\t")
            n = ++count[p[1]]
            start[p[1], n] = p[2] + 0
            end[p[1], n] = p[3] + 0
        }
        close(regfile)
    }
    FNR == 1 { n = count[FILENAME] }
    n == 0 { next }
    {
        after = 0
        for (i = 1; i <= n; i++) {
            if (FNR >= start[FILENAME, i] && FNR <= end[FILENAME, i]) next
            if (FNR > end[FILENAME, i]) after = 1
        }
        if (!after) next
        # POSIX awk has no word-boundary escape, so the word end is spelled
        # out: an item keyword is followed by whitespace, "!", "<" or "(",
        # never by a letter.
        if ($0 ~ /^(pub[[:space:]]*(\([^)]*\))?[[:space:]]*)?(fn|struct|enum|impl|trait|const|static|type|mod|use|unsafe|async|extern)[[:space:]!<(]/) {
            printf "%s:%d:%s\n", FILENAME, FNR, $0
        }
    }
' || true)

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
