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
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

hits=$(scan_production_hits '(^use[[:space:]]+.*HirVisit(Mut)?|^impl[[:space:]]+HirVisit(Mut)?)' "${TARGET_DIR}" || true)

if [[ -n "$hits" ]]; then
    echo "HirVisit / HirVisitMut found in axle_codegen production code:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Codegen must not walk the HIR for analysis. Stamp the fact"
    echo "as a field on HirProgram / HirFunction via an"
    echo "axle_sema::hir_builder::analysis::* pass and read it from"
    echo "the field at the call site instead."
    exit 1
fi

echo "OK: no HirVisit / HirVisitMut imports in axle_codegen."
