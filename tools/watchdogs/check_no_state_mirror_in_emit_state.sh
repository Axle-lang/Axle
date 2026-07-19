#!/usr/bin/env bash
# Forbid EmitState fields that mirror HIR-stamped data.
#
# CONV-004: codegen's `EmitState` must not carry HashMap mirrors of
# fields already stamped on `HirLocal` / `HirParameter`:
#
#   nonneg_locals          → HirIndexExpr.idx_signedness / HirLocal.known_nonneg
#   heap_buf_sizes         → HirLocal.static_buf_count
#   local_slot_classes     → HirLocal.slot_class
#   owned_ffi_string_locals → HirLocal.owns_ffi_string
#
# This watchdog refuses any such mirror — they all use the same
# `HashMap<u32, ...>` / `HashSet<u32>` shape and a future refactor
# that "needs a quick cache" would silently reopen the drift channel.
#
# Add a new name to BANNED only if you've also documented why the
# data can't live on `HirLocal` itself.

set -uo pipefail

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/3-codegen/axle_codegen/src/hir_codegen/ctx/emit_state.rs"

if [[ ! -f "$TARGET" ]]; then
    exit 0
fi

BANNED=(
    nonneg_locals
    heap_buf_sizes
    local_slot_classes
    owned_ffi_string_locals
)

found=0
for name in "${BANNED[@]}"; do
    if grep -q "\b${name}\b" "$TARGET"; then
        echo "EmitState reintroduces banned mirror field: $name"
        found=1
    fi
done

if [[ $found -ne 0 ]]; then
    echo
    echo "These names mirror HIR-stamped data. Read the field off"
    echo "HirLocal directly through cg.current_local(id) instead."
    exit 1
fi
