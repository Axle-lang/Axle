#!/usr/bin/env bash
# Reject any HIR-visitor / HIR-traversal imports in `axle_codegen`.
#
# Codegen must NEVER walk the HIR for analysis. Every cross-cutting
# fact codegen needs is a field on `HirProgram` / `HirFunction`
# produced by an `axle_sema::hir_builder::analysis::*` pass. A
# `HirVisit` / `HirVisitMut` impl in codegen is a leak: codegen
# re-deriving information sema should have stamped.
#
# The greps look for:
#   * `use axle_hir::HirVisit`     (trait import)
#   * `use axle_hir::HirVisitMut`  (mutable variant)
#   * `impl HirVisit`              (in-place impl)
#   * `impl HirVisitMut`
#
# Tolerated locations:
#   * `#[cfg(test)]` modules
#   * top-level `tests/` directories (integration tests)

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/axle_codegen/src"

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
PATTERN='(^use[[:space:]]+.*HirVisit(Mut)?|^impl[[:space:]]+HirVisit(Mut)?)'

if [[ -d "$TARGET_DIR" ]]; then
    while IFS= read -r file; do
        line_hits=$(grep -nE "$PATTERN" "$file" || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                echo "[FORBIDDEN] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$TARGET_DIR" -name '*.rs' -type f)
fi

if (( found_any == 1 )); then
    echo "HirVisit / HirVisitMut found in axle_codegen production code:"
    cat "$HITS"
    echo
    echo "Codegen must not walk the HIR for analysis. Stamp the fact"
    echo "as a field on HirProgram / HirFunction via an"
    echo "axle_sema::hir_builder::analysis::* pass and read it from"
    echo "the field at the call site instead."
    exit 1
fi

echo "OK: no HirVisit / HirVisitMut imports in axle_codegen."
