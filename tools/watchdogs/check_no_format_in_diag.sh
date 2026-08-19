#!/usr/bin/env bash
# CONV-008 — no inline `format!()` message body at a diagnostic site.
#
# A user-facing message lives in a typed factory (`error::msg::*` on the
# codegen side, `SemanticError::*` on the sema side). An inline `format!(…)`
# at the site duplicates the wording, so the slightest rewording means
# chasing every copy.
#
# Two shapes are forbidden, because rustfmt writes the same call both ways:
#   1. a `format!(` whose body spills past the line (no `)` on it);
#   2. a one-line `format!("… …", …)` whose format string carries a space —
#      prose, as opposed to a `format!("{}", x)` value fragment.
#
# A hit counts only when it is *at a diagnostic site*: the four-line lookback
# must mention `internal_err(`, `unsupported(`, `.message(` or `Err(`. The
# message factories themselves (`error/msg/*`, `error/mod.rs`) are the place
# the wording is supposed to live, so they are skipped.
#
# Tolerated: comment lines, and everything inside an inline test module.
#
# One awk pass over the tree: the two shapes, the comment filter, the
# production cut and the lookback are all line predicates, so they belong in one
# program rather than in a pipeline forked per file.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
)

EXISTING=()
for dir in "${TARGETS[@]}"; do
    [[ -d "$dir" ]] && EXISTING+=("$dir")
done

if ((${#EXISTING[@]} == 0)); then
    echo "OK: no inline format!() message body at diag sites in ${TARGETS[*]}."
    exit 0
fi

mapfile -t FILES < <(find "${EXISTING[@]}" -name '*.rs' -type f 2>/dev/null | sort)

# The message factories are where the wording is supposed to live.
KEPT=()
for f in "${FILES[@]}"; do
    case "$f" in
        */error/msg/* | */error/mod.rs) continue ;;
    esac
    KEPT+=("$f")
done

if ((${#KEPT[@]} == 0)); then
    echo "OK: no inline format!() message body at diag sites in ${TARGETS[*]}."
    exit 0
fi

REGIONS=$(mktemp)
trap 'rm -f "$REGIONS"' EXIT
test_regions_bulk "${KEPT[@]}" >"$REGIONS"

hits=$(printf '%s\0' "${KEPT[@]}" | xargs -0 awk -v regfile="$REGIONS" '
    BEGIN {
        # Only the FIRST region start is needed: this gate asks "where does the
        # production part stop", the same reading `test_boundary_line` gives.
        while ((getline row < regfile) > 0) {
            split(row, p, "\t")
            if (!(p[1] in stop) || p[2] + 0 < stop[p[1]]) stop[p[1]] = p[2] + 0
        }
        close(regfile)
    }
    FNR == 1 {
        limit = (FILENAME in stop) ? stop[FILENAME] : 999999
        delete line
    }
    { line[FNR] = $0 }
    FNR >= limit { next }
    {
        spills = ($0 ~ /format!\(/ && $0 !~ /format!\([^)]*\)/)
        prose = ($0 ~ /format!\("[^"]*[[:space:]][^"]*"[^)]*\)/)
        if (!spills && !prose) next
        body = $0
        sub(/^[[:space:]]+/, "", body)
        if (body ~ /^\/\//) next
        # Walk the four-line lookback for the diagnostic-construction context.
        first = (FNR > 4) ? FNR - 4 : 1
        for (i = first; i <= FNR; i++) {
            if (line[i] ~ /internal_err\(|unsupported\(|\.message\(|Err\(/) {
                printf "[FORBIDDEN] %s:%d:%s\n", FILENAME, FNR, $0
                break
            }
        }
    }
' || true)

if [[ -n "$hits" ]]; then
    echo "Inline format!() message body at diagnostic sites:"
    printf '%s\n' "$hits"
    echo
    echo "Move the message body to a factory in error/msg/* and call"
    echo "it from the site (e.g. msg::diamond_branch_without_exit())."
    exit 1
fi

echo "OK: no inline format!() message body at diag sites in ${TARGETS[*]}."
