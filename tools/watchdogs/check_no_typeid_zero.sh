#!/usr/bin/env bash
# Reject `TypeId::new(0)` / `TypeId::default()` in production code.
#
# `TypeId(0)` is the sentinel for "unresolved" / "synthetic placeholder"
# in `axle_hir::ids`. Index 0 is minted like any other id — in
# registration order by `HirProgram::push_type`
# (`crates/0-base/axle_hir/src/program/mod.rs`) — so it belongs to the first
# type sema pre-registers. `TypeId::new(0)` is legitimate inside
# `crates/0-base/axle_hir/src/` and inside test harnesses that synthesise HIR
# by hand. Anywhere else, a `TypeId::new(0)` means a sema lowering
# forgot to resolve a type and is about to feed codegen a sentinel that
# aliases the slot-0 type — silently corrupting GEPs, vtable lookups,
# or alignment computations.
# `TypeId::default()` derives to that same index-0 sentinel, so it is
# banned in production for the identical reason.
#
# Tolerated locations:
#   * `crates/0-base/axle_hir/src/` — the definition + test helpers live here.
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
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
)

hits=$(scan_production_hits 'TypeId::(new\(0\)|default\(\))' "${TARGETS[@]}" | grep -vE ':[0-9]+:[[:space:]]*//' || true)

if [[ -n "$hits" ]]; then
    echo "TypeId::new(0) / TypeId::default() found outside #[cfg(test)] in production code:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Resolve the type via the LowerCtx naming table or the stdlib"
    echo "metadata before constructing the TypeId. The value 0 aliases"
    echo "whichever type owns slot 0 (the first type sema pre-registers)"
    echo "— feeding it to codegen corrupts that slot's GEP/vtable layout."
    exit 1
fi

echo "OK: no TypeId::new(0) / TypeId::default() in production code under ${TARGETS[*]}."
