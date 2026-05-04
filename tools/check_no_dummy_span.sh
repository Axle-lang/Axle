#!/usr/bin/env bash
# Reject `Span::dummy()` outside test code.
#
# Vague 1 of the rearchitecture (`AXLE_REARCHITECTURE.md` §5.1, F-12) keeps
# `Span::dummy()` as a deprecated shim for the test harness, but new
# production code in `axle_codegen` and `axle_sema` must use a typed
# variant of `Span` (`Source` / `Inherited` / `RuntimeSynth`) instead.
#
# Tolerated locations:
#   * `#[cfg(test)]` modules
#   * functions named `fn test_*`
#   * top-level `tests/` directories
#   * `axle_diagnostics` itself (definition + back-compat shim)
#   * `axle_common::span` re-export (no longer hand-defines dummy)

set -euo pipefail

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_codegen/src"
    "${ROOT}/crates/axle_sema/src"
)

# Collect lines that mention Span::dummy(), then strip:
# - test modules (#[cfg(test)] block lines and everything below `mod tests`)
# - lines belonging to test fns (`fn test_…`)
# - the test harness file path filter
HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        # Files named `tests.rs` / `*_tests.rs` are pulled in
        # under `#[cfg(test)] #[path = "tests.rs"] mod tests;` from
        # a sibling module — the gate is on the `mod` line, not
        # inside the file itself, so heuristics that scan for
        # `#[cfg(test)]` in the file miss them. Treat the whole
        # file as test code.
        base=$(basename "$file")
        if [[ "$base" == "tests.rs" || "$base" == *"_tests.rs" ]]; then
            continue
        fi
        # Find lines with Span::dummy()
        line_hits=$(grep -n 'Span::dummy()' "$file" || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        # Find the start of the test module, if any. If absent,
        # use a sentinel (every line counts as production).
        test_start=$(grep -nE '^[[:space:]]*#\[cfg\(test\)\]|^[[:space:]]*mod tests\b' "$file" | head -1 | cut -d: -f1 || true)
        if [[ -z "$test_start" ]]; then
            test_start=999999
        fi

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                # Production-code hit.
                echo "[FORBIDDEN] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$dir" -name '*.rs' -type f)
done

if (( found_any == 1 )); then
    echo "Span::dummy() found outside #[cfg(test)] in production code:"
    cat "$HITS"
    echo
    echo "Use Span::Source(SourceSpan::new(...)) for real spans, or"
    echo "Span::RuntimeSynth { function } when synthesising codegen-only nodes."
    exit 1
fi

echo "OK: no Span::dummy() in production code under ${TARGETS[*]}."
