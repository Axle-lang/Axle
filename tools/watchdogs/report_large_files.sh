#!/usr/bin/env bash
# Report every Rust source file in `crates/` that exceeds the
# review-friendliness threshold. Distinct from
# `axle_internal_lint`'s `file-too-long` rule which enforces a hard cap — this
# script is informational: it surfaces candidates for splitting so
# a maintainer can decide which ones warrant a real refactor.
#
# Usage:
#   bash tools/watchdogs/report_large_files.sh                # default 450
#   bash tools/watchdogs/report_large_files.sh 600            # custom threshold
#   bash tools/watchdogs/report_large_files.sh 450 src/      # custom root
#
# Output columns:
#   total_lines  prod_lines  test_lines  path
#
# "prod_lines" is the line count outside `#[cfg(test)]` modules,
# matching the rule used by `axle_internal_lint` `file-too-long`. A file whose
# bulk is inline test code is rarely a split candidate, so the
# two columns make the difference visible at a glance.
#
# Sorted descending by total_lines. Always exits 0 — this is a
# report, not a gate.

set -euo pipefail

THRESHOLD="${1:-450}"
ROOT="${2:-crates/}"

if [[ ! -d "$ROOT" ]]; then
    echo "report_large_files: root '$ROOT' does not exist." >&2
    exit 1
fi

# Strip the contents of every `#[cfg(test)] mod tests { ... }` (or
# any other `#[cfg(test)] mod NAME { ... }`) so prod_lines reflects
# what a user actually has to read to understand the file. Uses awk
# with a simple brace counter — robust enough for the workspace's
# uniform `mod tests { ... }` layout.
strip_cfg_test() {
    awk '
        BEGIN { depth = 0; in_test = 0 }
        {
            if (in_test) {
                # Count braces in the current line. Once depth hits
                # zero we exit the test module on this line.
                line = $0
                # Tally { and }
                n_open  = gsub(/\{/, "{", line)
                n_close = gsub(/\}/, "}", line)
                depth += n_open - n_close
                if (depth <= 0) {
                    in_test = 0
                    depth = 0
                }
                next
            }
            if ($0 ~ /^[[:space:]]*#\[cfg\(test\)\][[:space:]]*$/) {
                # Next line should be `mod NAME {`. Peek by tracking
                # state — set a one-shot flag.
                expect_mod = 1
                next
            }
            if (expect_mod) {
                expect_mod = 0
                if ($0 ~ /^[[:space:]]*(pub[[:space:]]*\([^)]*\)[[:space:]]*)?mod[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]*\{/) {
                    in_test = 1
                    depth = 1
                    # Account for any extra braces on the same line
                    line = $0
                    n_open  = gsub(/\{/, "{", line)
                    n_close = gsub(/\}/, "}", line)
                    depth += (n_open - 1) - n_close
                    if (depth <= 0) {
                        in_test = 0
                        depth = 0
                    }
                    next
                }
                # Not a mod opener — restore the line we skipped.
                print prev
            }
            print
            prev = $0
        }
    '
}

printf '%-7s %-7s %-7s %s\n' 'total' 'prod' 'tests' 'path'
printf '%-7s %-7s %-7s %s\n' '-----' '----' '-----' '----'

# One awk pass emits `<total> <path>` per file — replacing a per-file
# `wc -l` fork over every `.rs` (~900 files). Only files at/over the
# threshold then pay the `strip_cfg_test` cost (a handful), so the ~900
# short-file forks vanish.
find "$ROOT" -type f -name '*.rs' -print0 |
    xargs -0 -r awk '
        FILENAME != cur { if (cur != "") print n, cur; cur = FILENAME }
        { n = FNR }
        END { if (cur != "") print n, cur }
    ' |
    while read -r total f; do
        if (( total < THRESHOLD )); then
            continue
        fi
        prod=$(strip_cfg_test < "$f" | wc -l)
        tests=$(( total - prod ))
        # Tab between counts so the sort below treats them as numeric
        # fields independent of column padding.
        printf '%d\t%d\t%d\t%s\n' "$total" "$prod" "$tests" "$f"
    done |
    sort -rn |
    while IFS=$'\t' read -r total prod tests path; do
        printf '%-7d %-7d %-7d %s\n' "$total" "$prod" "$tests" "$path"
    done

exit 0
