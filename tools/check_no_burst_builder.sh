#!/usr/bin/env bash
# Reject a raw builder "burst" binding (`let b = &cg.mcg.builder;`) in codegen
# production.
#
# A burst — `let b = &cg.mcg.builder;` followed by a run of `b.build_*(…)`
# calls — bypasses the kernel's guarded `FnBuilder` (`cg.ir()`): its `br` /
# `cond_br` / `ret` / `switch` skip the `require_open_block` check, and its
# `build_phi` skips the empty-/type-mismatch φ check. Every IR op has a
# guarded wrapper on `cg.ir()` (terminators, φ via `phi_seal`, arithmetic,
# casts, vector ops, `store`/`load`/`call`).
#
# The gate targets the *binding* (`let … = &cg.mcg.builder`) — the sequential
# hazard surface — not a one-shot `&cg.mcg.builder` handed to a value-op helper
# (`slot.read(&cg.mcg.builder, …)`, `build_int_op(&cg.mcg.builder, …)`), which
# emits a single benign value op and hosts no terminator. The `unsafe
# build_in_bounds_gep` also stays (inkwell marks GEP `unsafe`, kernel
# `#![forbid(unsafe_code)]`s) — written inline, not bound.
#
# Two bindings are exempt because the guarded `cg.ir()` wrappers structurally
# cannot serve them (neither hosts a terminator, so both are safe as raw
# value-op bursts):
#   - ops/mod.rs            — `b` is passed by value into `reconcile_bitop_widths`
#                             / `match_shift_width`, helpers that take `&Builder`;
#                             not a `.build_*` chain.
#   - ops/vector_div_guard.rs — operates on `VectorValue`s; the kernel's
#                             `int_compare` / `and` / `or` wrappers are scalar
#                             (`IntValue`) only.
#
# Tolerated: `tests/` dirs, `tests.rs` / `*_tests.rs`, `src/tests/`, inline
# test modules (via tools/lib/test_boundary.sh), comment lines.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/axle_codegen/src"

hits=$(scan_production_hits 'let[[:space:]]+[A-Za-z_][A-Za-z0-9_]*[[:space:]]*=[[:space:]]*&cg\.mcg\.builder' "${TARGET}" \
    | grep -vE ':[0-9]+:[[:space:]]*//' \
    | grep -vE '/hir_codegen/ops/mod\.rs:|/hir_codegen/ops/vector_div_guard\.rs:' || true)

if [[ -n "$hits" ]]; then
    echo "raw '&cg.mcg.builder' burst binding found in codegen production:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Route every op through the guarded builder 'cg.ir()' — terminators"
    echo "(br/cond_br/ret/switch), φ via 'phi_seal', arithmetic / casts /"
    echo "vector ops / store / load / call. The only raw builder use is the"
    echo "unsafe 'cg.mcg.builder.build_in_bounds_gep(…)' (written inline, not"
    echo "bound with '&'). A burst bypasses the require_open_block / φ guards."
    exit 1
fi

echo "OK: no raw '&cg.mcg.builder' burst binding in codegen production."
