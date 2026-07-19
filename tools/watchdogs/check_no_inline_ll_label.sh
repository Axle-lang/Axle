#!/usr/bin/env bash
# Reject `format!("some.llvm.label.{}", …)` patterns in codegen
# outside of `crates/3-codegen/axle_codegen/src/labels.rs`.
#
# Every LLVM label / global / intrinsic name handed to inkwell goes
# through a typed factory in `labels.rs` (`ll_load_local`,
# `ll_field_gep`, `ll_string_global`, `ll_fma_intrinsic`, …). The grep
# below catches new inline label `format!`s that bypass the central
# table.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"
LABELS_FILE="${TARGET_DIR}/labels.rs"

# Heuristic: format!-call producing a string with a dot-separated
# label prefix that looks like an LLVM label fragment (lowercase
# alphabetic + dot or starting with `.str`/`llvm.`/`__axle`). The
# capture is intentionally narrow to avoid flagging diagnostic
# messages, which start with a space or capital. labels.rs (the central
# factory table) is exempt.
hits=$(scan_production_hits 'format!\("(\.str|llvm\.|__axle|[a-z]+\.[a-z._]+)\.\{' "$TARGET_DIR" | grep -vF "${LABELS_FILE}:" || true)

if [[ -n "$hits" ]]; then
    echo "Inline LLVM-label format!() calls found in codegen:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN] \1: /'
    echo
    echo "Add a \`pub fn ll_*(…) -> String\` factory in"
    echo "crates/3-codegen/axle_codegen/src/labels.rs and route the call site"
    echo "through it. Inline label formatting bypasses the central"
    echo "label table and is rejected by CI."
    exit 1
fi

echo "OK: no inline LLVM-label format!() calls under ${TARGET_DIR}."
