#!/usr/bin/env bash
# Reject temporal / process markers in sema + codegen comments.
#
# A comment must describe the current state as definitive — not narrate
# how the code got there or reference a transient process artefact.
# Audit IDs ("audit B.7", "S4-9", "W2.6", "C-06", "vague 6"), commit /
# PR references ("in this commit", "a future PR"), and scratch markers
# ("TODO", "FIXME", "XXX", "WIP", "for now") all rot: the audit is gone
# in three months and "for now" never names when. Live notes belong in
# `.claude/roadmap/remaining.md`, not dated into the source.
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

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_sema/src"
    "${ROOT}/crates/axle_codegen/src"
)

# Process / PR markers + scratch hedges (case-insensitive).
PATTERN_CI='in this commit|a future PR|future PRs|\bfor now\b'
# Audit / sprint / wave IDs + uppercase scratch markers (case-sensitive
# so `!xxx` LLVM metadata and `E0700-E0706` code ranges don't match).
PATTERN_CS='\bTODO\b|\bFIXME\b|\bXXX\b|\bWIP\b|\baudit [A-Z]?[0-9]|\bsprint-?[0-9]|\bvague[ -][0-9]|\b[A-Z][0-9]\.[0-9]\b|\b[A-Z][0-9]-[0-9]+\b|\b[A-Z]-[0-9][0-9]\b'

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        base=$(basename "$file")
        if [[ "$base" == "tests.rs" || "$base" == *"_tests.rs" ]]; then
            continue
        fi
        if [[ "$file" == *"/src/tests/"* ]]; then
            continue
        fi

        line_hits=$( { grep -niE "$PATTERN_CI" "$file" || true; grep -nE "$PATTERN_CS" "$file" || true; } | sort -t: -k1,1n -u)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                echo "[FORBIDDEN] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$dir" -name '*.rs' -type f)
done

if (( found_any == 1 )); then
    echo "Temporal / process markers found in sema / codegen comments:"
    cat "$HITS"
    echo
    echo "Describe the current state as definitive. Move any live note"
    echo "(deadline, planned follow-up, audit item) to"
    echo ".claude/roadmap/remaining.md instead of dating it in the code."
    echo
    echo "See CONV-031."
    exit 1
fi

echo "OK: no temporal / process markers in sema / codegen comments."
