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

ROOT="${1:-$(pwd)}"
TARGETS=(
    "${ROOT}/crates/axle_codegen/src"
    "${ROOT}/crates/axle_sema/src"
    "${ROOT}/crates/axle_hir/src"
    "${ROOT}/crates/axle_cli/src"
    "${ROOT}/crates/axle_lsp/src"
    "${ROOT}/crates/axle_doc/src"
)

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
# Matches `"__axle_*"` string literals (the convention used by every
# FFI symbol declared in `axle_common::abi::symbol::*`). The shorter
# `axle_*` pattern would catch unrelated TBAA / metadata scope names
# like `"axle_unknown"` which are not FFI symbols.
PATTERN='"__axle_[A-Za-z0-9_]+"'

for dir in "${TARGETS[@]}"; do
    if [[ ! -d "$dir" ]]; then continue; fi
    while IFS= read -r file; do
        line_hits=$(grep -nE "$PATTERN" "$file" || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            line_body=$(echo "$hit" | cut -d: -f2-)
            # Skip doc-comments and ordinary // comments.
            case "$(echo "$line_body" | sed 's/^[[:space:]]*//')" in
                '//'*|'///'*|'//!'*) continue ;;
            esac
            if (( line_no >= test_start )); then continue; fi
            echo "[FORBIDDEN] ${file}:${line_no}: ${line_body}" >> "$HITS"
            found_any=1
        done <<< "$line_hits"
    done < <(find "$dir" -name '*.rs' -type f)
done

if (( found_any == 1 )); then
    echo "Inline ABI symbol literals found:"
    cat "$HITS"
    echo
    echo "Add the symbol to axle_common::abi::symbol::* (or"
    echo "stdlib_naming::*) and import it. The table is the single"
    echo "source of truth — a rename there must flow through codegen"
    echo "mechanically, not by hand-edit."
    exit 1
fi

echo "OK: no inline ABI symbol literals outside axle_common::abi."
