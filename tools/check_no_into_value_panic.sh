#!/usr/bin/env bash
# Reject inkwell's panicking `into_*_value()` downcasts in codegen production.
#
# `BasicValueEnum::into_int_value()` (and the float / pointer / struct / vector
# / array siblings) abort the process on a kind mismatch with no diagnostic —
# the unwind can even cross the FFI boundary. The codegen kernel exposes the
# fallible `expect_int(value, "<invariant>")?` family
# (`axle_codegen_kernel::builder::downcast`) that surfaces a typed
# `IrError::Shape` instead, propagated as a `CodegenError` via the existing
# `From<IrError>`. Every statically-correct downcast in a `Result`-returning
# lowering fn goes through `expect_*`.
#
# Tolerated locations:
#   * `tests/` dirs, `tests.rs` / `*_tests.rs`, `src/tests/`, inline test
#     modules (see tools/lib/test_boundary.sh), and comment lines.
#   * three files carrying downcasts that `expect_*` structurally cannot serve
#     — a `build_insert_value` result is an `AggregateValueEnum` (not a
#     `BasicValueEnum`, so `expect_struct` does not typecheck), and one helper
#     returns `Option`, not `Result` (so `?` cannot propagate an `IrError`):
#       - hir_codegen/nullable.rs        (nullable-struct inserts)
#       - hir_codegen/ops/mod.rs         (Option-returning bool_trunc_source)
#       - hir_codegen/aggregates/mod.rs  (enum-tag wrap insert)
#     These are the only exemptions; a NEW `into_*_value` in any other codegen
#     file must use `expect_*`.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/axle_codegen/src"

PATTERN='\.into_(int|float|pointer|struct|vector|array)_value\('

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
if [[ -d "$TARGET" ]]; then
    while IFS= read -r file; do
        base=$(basename "$file")
        if [[ "$base" == "tests.rs" || "$base" == *"_tests.rs" ]]; then
            continue
        fi
        if [[ "$file" == *"/src/tests/"* ]]; then
            continue
        fi
        # Documented aggregate / Option exemptions.
        if [[ "$file" == *"/hir_codegen/nullable.rs" \
            || "$file" == *"/hir_codegen/ops/mod.rs" \
            || "$file" == *"/hir_codegen/aggregates/mod.rs" ]]; then
            continue
        fi

        line_hits=$(grep -nE "$PATTERN" "$file" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -z "$line_hits" ]]; then continue; fi

        test_start=$(test_boundary_line "$file")

        while IFS= read -r hit; do
            line_no=$(echo "$hit" | cut -d: -f1)
            if (( line_no < test_start )); then
                echo "[FORBIDDEN] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
                found_any=1
            fi
        done <<< "$line_hits"
    done < <(find "$TARGET" -name '*.rs' -type f)
fi

if (( found_any == 1 )); then
    echo "panicking into_*_value() found in codegen production:"
    cat "$HITS"
    echo
    echo "Replace with the kernel's fallible downcast:"
    echo "  expect_int(<value>, \"<invariant>\")?   (also expect_{float,ptr,struct,vector})"
    echo "from 'use axle_codegen_kernel::{…};'. It surfaces a typed IrError::Shape"
    echo "instead of aborting the process; '?' propagates via From<IrError>."
    exit 1
fi

echo "OK: no panicking into_*_value() in codegen production (outside the documented aggregate/Option exemptions)."
