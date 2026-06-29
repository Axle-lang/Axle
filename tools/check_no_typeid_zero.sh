#!/usr/bin/env bash
# Reject `TypeId::new(0)` / `TypeId::default()` in production code.
#
# `TypeId(0)` is the sentinel for "unresolved" / "synthetic placeholder"
# in `axle_hir::ids`. It's legitimate inside the type-table seeding logic
# (`axle_hir::program::initial_types` reserves index 0) and inside test
# harnesses that synthesise HIR by hand. Anywhere else, a `TypeId::new(0)`
# means a sema lowering forgot to resolve a type and is about to feed
# codegen a sentinel that aliases the "Object" / "Unit" pre-seeded slot
# — silently corrupting GEPs, vtable lookups, or alignment computations.
# `TypeId::default()` derives to that same index-0 sentinel, so it is
# banned in production for the identical reason.
#
# Tolerated locations:
#   * `crates/axle_hir/src/` — the definition + test helpers live here.
#   * `#[cfg(test)]` modules (inline at the bottom of any source file).
#   * `tests.rs` / `*_tests.rs` files pulled in via
#     `#[cfg(test)] #[path = "tests.rs"] mod tests;`.
#   * `tests/` directories.
#
# Same shape as `tools/check_no_dummy_span.sh`.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_codegen/src"
    "${ROOT}/crates/axle_sema/src"
)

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
        # Skip lines that are comments — doc-comments naming the
        # sentinel as an anti-pattern are tolerated.
        line_hits=$(grep -nE 'TypeId::(new\(0\)|default\(\))' "$file" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        # Find the start of the inline test module, if any. Lines
        # below that boundary are test code; treat them as tolerated.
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
    echo "TypeId::new(0) / TypeId::default() found outside #[cfg(test)] in production code:"
    cat "$HITS"
    echo
    echo "Resolve the type via the LowerCtx naming table or the stdlib"
    echo "metadata before constructing the TypeId. The sentinel value 0"
    echo "is reserved for the pre-seeded 'Object' slot — feeding it to"
    echo "codegen aliases that slot's GEP/vtable layout."
    exit 1
fi

echo "OK: no TypeId::new(0) / TypeId::default() in production code under ${TARGETS[*]}."
