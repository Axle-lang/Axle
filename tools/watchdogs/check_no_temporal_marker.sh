#!/usr/bin/env bash
# Reject temporal / process markers in sema + codegen comments.
#
# A comment must describe the current state as definitive — not narrate
# how the code got there or reference a transient process artefact.
# Audit IDs ("audit B.7", "S4-9", "W2.6", "C-06", "vague 6"), commit /
# PR references ("in this commit", "a future PR"), and scratch markers
# ("TODO", "FIXME", "XXX", "WIP", "for now") all rot: the audit is gone
# in three months and "for now" never names when. Live notes belong in
# `.claude/roadmap/README.md`, not dated into the source.
#
# This gate targets the unambiguous process markers above, not generic
# English. Historical narration ("codegen no longer / used to / was
# previously …") is reviewed by the `reviewer` agent — grepping it
# mechanically collides with legitimate present-tense uses ("used to"
# = "in order to", a cache's "previously-stored" entry, a scope that is
# "no longer visible").
#
# Tolerated: `tests/` dirs, `tests.rs` / `*_tests.rs`, inline test
# modules (see tools/lib/test_boundary.sh).
#
# See CONV-031.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/0-base/axle_common/src"
    "${ROOT}/crates/0-base/axle_hir/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/6-tools/axle_mcp/src"
)

# Process / PR markers + scratch hedges (case-insensitive).
PATTERN_CI='in this commit|a future PR|future PRs|\bfor now\b'
# Audit / sprint / wave IDs + uppercase scratch markers (case-sensitive
# so `!xxx` LLVM metadata and `E0700-E0706` code ranges don't match).
PATTERN_CS='\bTODO\b|\bFIXME\b|\bXXX\b|\bWIP\b|\baudit [A-Z]?[0-9]|\bsprint-?[0-9]|\bvague[ -][0-9]|\b[A-Z][0-9]\.[0-9]\b|\b[A-Z][0-9]-[0-9]+\b|\b[A-Z]-[0-9][0-9]\b'

# `R-01`…`R-09` are the permanent layering rules (ARCHITECTURE.md), not audit
# IDs: they name a rule that still holds, which is exactly what CONV-031 asks a
# comment to describe. The audit-ID shape `\b[A-Z]-[0-9][0-9]\b` cannot tell
# them apart, so they are exempted by name rather than by weakening the shape.
PERMANENT_RULE_IDS='\bR-0[1-9]\b'

# Two whole-tree greps (case-insensitive + case-sensitive) merged and
# deduped, then production-filtered lazily. This scanner deliberately does
# NOT drop comment lines — the markers live in comments.
# The exemption is applied by re-testing the line with the permanent rule IDs
# removed, not by dropping any line that mentions one: a comment carrying both
# `R-04` and a real marker must still be reported, and a blanket `grep -v`
# would silence it.
drop_permanent_rule_ids() {
    while IFS= read -r line; do
        [[ -z "$line" ]] && continue
        if grep -qE -- "$PATTERN_CS" <<<"${line//R-0[1-9]/}"; then
            printf '%s\n' "$line"
        fi
    done
}

hits=$(
    {
        grep -rniE --include='*.rs' -- "$PATTERN_CI" "${TARGETS[@]}" 2>/dev/null
        grep -rnE --include='*.rs' -- "$PATTERN_CS" "${TARGETS[@]}" 2>/dev/null \
            | drop_permanent_rule_ids
    } | sort -u | filter_production_hits || true
)

if [[ -n "$hits" ]]; then
    echo "Temporal / process markers found in production comments:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Describe the current state as definitive. Move any live note"
    echo "(deadline, planned follow-up, audit item) to"
    echo ".claude/roadmap/README.md instead of dating it in the code."
    echo
    echo "See CONV-031."
    exit 1
fi

echo "OK: no temporal / process markers in production comments."
