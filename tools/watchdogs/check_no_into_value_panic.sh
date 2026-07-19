#!/usr/bin/env bash
# Reject inkwell's panicking `into_*_value()` / `into_*_type()` downcasts in
# codegen production.
#
# `BasicValueEnum::into_int_value()` and `BasicTypeEnum::into_int_type()` (and
# the float / pointer / struct / vector / array siblings) abort the process on a
# kind mismatch with no diagnostic — the unwind can even cross the FFI boundary.
# The codegen kernel exposes the fallible `expect_int(value, "<invariant>")?`
# value family AND the `expect_int_type(ty, "<invariant>")?` type family
# (`axle_codegen_kernel::builder::downcast`), each surfacing a typed
# `IrError::Shape` instead, propagated as a `CodegenError` via the existing
# `From<IrError>`. Every statically-correct downcast in a `Result`-returning
# lowering fn goes through `expect_*` / `expect_*_type`.
#
# Tolerated locations:
#   * `tests/` dirs, `tests.rs` / `*_tests.rs`, `src/tests/`, inline test
#     modules (see tools/lib/test_boundary.sh), and comment lines.
#   * one file carrying a downcast that `expect_*` structurally cannot serve —
#     an `Option`-returning helper (so `?` cannot propagate an `IrError`):
#       - hir_codegen/ops/mod.rs         (Option-returning bool_trunc_source)
#     This is the only exemption; a NEW `into_*_value` in any other codegen
#     file must use `expect_*` (or, for a `build_insert_value` aggregate,
#     `expect_aggregate_struct`).

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/3-codegen/axle_codegen/src"

PATTERN='\.into_(int|float|pointer|struct|vector|array)_(value|type)\('

hits=$(scan_production_hits "$PATTERN" "${TARGET}" | grep -vE ':[0-9]+:[[:space:]]*//' | grep -vE '/hir_codegen/ops/mod\.rs:' || true)

if [[ -n "$hits" ]]; then
    echo "panicking into_*_value() / into_*_type() found in codegen production:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Replace with the kernel's fallible downcast:"
    echo "  expect_int(<value>, \"<invariant>\")?        (value: also float/ptr/struct/vector)"
    echo "  expect_int_type(<ty>, \"<invariant>\")?      (type:  also float/ptr/struct/vector/array)"
    echo "from 'use axle_codegen_kernel::{…};'. It surfaces a typed IrError::Shape"
    echo "instead of aborting the process; '?' propagates via From<IrError>."
    exit 1
fi

echo "OK: no panicking into_*_value()/into_*_type() in codegen production (outside the documented aggregate/Option exemptions)."
