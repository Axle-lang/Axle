#!/usr/bin/env bash
# Reject a raw `.alloca(` anywhere in codegen except the entry-block helper.
#
# Every stack allocation in a generated Axle function MUST live in the
# function's entry block: LLVM's `mem2reg` only promotes entry allocas to SSA,
# and an alloca dropped inside a loop body re-allocates a fresh slot per
# iteration — after enough iterations the process overflows its stack. The one
# correct spot is `ProgramCodegen::entry_slot` (`alloc/stack.rs`), which routes
# through the kernel's `FnBuilder::alloca_in_entry`; `FnBuilder::slot_in_entry`
# is the same door for a site that wants the typed `Addr` straight. Any other
# `cg.ir().alloca(…)` is a wrong-block hazard.
#
# (`alloca_in_entry` / `slot_in_entry` do NOT match the pattern — the char after
# `alloca` is `_`, and `slot_in_entry` does not contain `alloca` at all.)
#
# Tolerated locations:
#   * `crates/3-codegen/axle_codegen/src/hir_codegen/alloc/stack.rs` (the canonical home).
#   * `tests/` directories and `tests.rs` / `*_tests.rs` files.
#   * `src/tests/` subdirectories and inline test modules.
#   * comment lines.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/3-codegen/axle_codegen/src"

# A raw alloca call (`.alloca(`), not the entry-block helper (`.alloca_in_entry(`).
PATTERN='\.alloca\('

hits=$(scan_production_hits "$PATTERN" "${TARGET}" | grep -vE ':[0-9]+:[[:space:]]*//' | grep -vE '/alloc/stack\.rs:' || true)

if [[ -n "$hits" ]]; then
    echo "raw '.alloca(' found outside the entry-block helper:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Every alloca must live in the function entry block — use"
    echo "'cg.entry_slot(ty, name)' (alloc/stack.rs), which routes"
    echo "through the kernel's 'FnBuilder::alloca_in_entry'. A body-positioned"
    echo "alloca re-allocates per loop iteration and overflows the stack."
    exit 1
fi

echo "OK: no raw '.alloca(' outside the entry-block helper in axle_codegen."
