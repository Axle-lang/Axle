#!/usr/bin/env bash
# Reject inline symbol-name string literals outside their central
# table: `"__axle_*"` (the runtime ABI, `axle_common::abi`) and
# `"llvm.*"` (the LLVM intrinsic surface, `axle_codegen::labels`).
#
# Every runtime symbol name (allocator, exception throw/take, refcount,
# arena, mutex, shared, panic, …) has a typed constant in
# `crates/0-base/axle_common/src/abi.rs`. New code reaching for a literal
# bypasses the table and creates a drift channel: a rename in the
# runtime no longer flows mechanically through codegen.
#
# The `@llvm.*` intrinsics an emit site calls are the same kind of
# name under the same kind of contract — LLVM's, not the runtime's, and
# it does rename them across releases (`llvm.lifetime.start` gaining its
# `.p0` suffix, `llvm.memcpy` its address-space overloads). Their single
# table is `crates/3-codegen/axle_codegen/src/labels.rs`, which holds both
# the fixed spellings (`LL_INTR_ASSUME`) and the width/lane-parameterised
# factories (`ll_ctlz_intrinsic`, `ll_vector_reduce_add_intrinsic`) — a
# spelling built anywhere else can pick the wrong overload for its
# operand type, which links and then miscompiles.
#
# Tolerated locations:
#   * `crates/0-base/axle_common/src/abi.rs` (the definitions themselves)
#   * `crates/3-codegen/axle_codegen/src/labels.rs` (the `llvm.*` table)
#   * `crates/5-stdlib/axle_stdlib_macros/` (the proc-macro that mangles names)
#   * `crates/5-stdlib/axle_stdlib/build.rs` and `build_modules/` (build pipeline
#     emits the names by construction)
#   * `crates/4-runtime/axle_runtime/` (the C-ABI implementations; their function
#     names ARE the symbols)
#   * `crates/5-stdlib/axle_stdlib/native/` (native FFI shims declare the names)
#   * doc-comments (`///` lines)
#   * `#[cfg(test)]` modules and `tests/` directories

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/3-codegen/axle_codegen/src"
    "${ROOT}/crates/3-codegen/axle_codegen_kernel/src"
    "${ROOT}/crates/2-sema/axle_sema/src"
    "${ROOT}/crates/0-base/axle_hir/src"
    "${ROOT}/crates/6-tools/axle_cli/src"
    "${ROOT}/crates/6-tools/axle_lsp/src"
    "${ROOT}/crates/6-tools/axle_doc/src"
)
LABELS_FILE="${ROOT}/crates/3-codegen/axle_codegen/src/labels.rs"

# Matches `"__axle_*"` string literals (the convention used by every
# FFI symbol declared in `axle_common::abi::symbol::*`). The shorter
# `axle_*` pattern would catch unrelated TBAA / metadata scope names
# like `"axle_unknown"` which are not FFI symbols. Alongside it,
# `"llvm.*"` in either shape: a complete literal (`"llvm.assume"`) and
# a `format!`-built one (`format!("llvm.ctlz.i{}", bits)`), the latter
# being how an overloaded intrinsic's suffix gets picked. Pure comment
# lines (`//`, `///`, `//!`) are dropped, and `labels.rs` — the table
# holding every legitimate `llvm.*` spelling — is exempt.
hits=$(scan_production_hits '"__axle_[A-Za-z0-9_]+"|"llvm\.[A-Za-z0-9_.]*"|format!\("llvm\.' "${TARGETS[@]}" \
    | grep -vF "${LABELS_FILE}:" \
    | grep -vE ':[0-9]+:[[:space:]]*//' || true)

if [[ -n "$hits" ]]; then
    echo "Inline ABI / LLVM-intrinsic symbol literals found:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Add the symbol to its table and import it:"
    echo "  * __axle_* -> axle_common::abi::symbol::* (or stdlib_naming::*)"
    echo "  * llvm.*   -> a LL_INTR_* const or ll_*_intrinsic(…) factory in"
    echo "    crates/3-codegen/axle_codegen/src/labels.rs"
    echo "The table is the single source of truth — a rename there must"
    echo "flow through codegen mechanically, not by hand-edit."
    exit 1
fi

echo "OK: no inline ABI / LLVM-intrinsic symbol literals outside their tables."
