#!/usr/bin/env bash
# Reject inline `"__axle_*"` / `"axle_*"` string literals outside the
# central ABI table in `axle_common::abi`.
#
# Every runtime symbol name (allocator, exception throw/take, refcount,
# arena, mutex, shared, panic, …) has a typed constant in
# `crates/axle_common/src/abi.rs`. New code reaching for a literal
# bypasses the table and creates a drift channel: a rename in the
# runtime no longer flows mechanically through codegen.
#
# Tolerated locations:
#   * `crates/axle_common/src/abi.rs` (the definitions themselves)
#   * `crates/axle_stdlib_macros/` (the proc-macro that mangles names)
#   * `crates/axle_stdlib/build.rs` and `build_modules/` (build pipeline
#     emits the names by construction)
#   * `crates/axle_runtime/` (the C-ABI implementations; their function
#     names ARE the symbols)
#   * `crates/axle_stdlib/native/` (native FFI shims declare the names)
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
    "${ROOT}/crates/axle_codegen/src"
    "${ROOT}/crates/axle_sema/src"
    "${ROOT}/crates/axle_hir/src"
    "${ROOT}/crates/axle_cli/src"
    "${ROOT}/crates/axle_lsp/src"
    "${ROOT}/crates/axle_doc/src"
)

# Matches `"__axle_*"` string literals (the convention used by every
# FFI symbol declared in `axle_common::abi::symbol::*`). The shorter
# `axle_*` pattern would catch unrelated TBAA / metadata scope names
# like `"axle_unknown"` which are not FFI symbols. Pure comment lines
# (`//`, `///`, `//!`) are dropped.
hits=$(scan_production_hits '"__axle_[A-Za-z0-9_]+"' "${TARGETS[@]}" | grep -vE ':[0-9]+:[[:space:]]*//' || true)

if [[ -n "$hits" ]]; then
    echo "Inline ABI symbol literals found:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Add the symbol to axle_common::abi::symbol::* (or"
    echo "stdlib_naming::*) and import it. The table is the single"
    echo "source of truth — a rename there must flow through codegen"
    echo "mechanically, not by hand-edit."
    exit 1
fi

echo "OK: no inline ABI symbol literals outside axle_common::abi."
