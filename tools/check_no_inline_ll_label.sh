#!/usr/bin/env bash
# Reject `format!("some.llvm.label.{}", …)` patterns in codegen
# outside of `crates/axle_codegen/src/labels.rs`.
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

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/axle_codegen/src"
LABELS_FILE="${TARGET_DIR}/labels.rs"

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

# Heuristic: format!-call producing a string with a dot-separated
# label prefix that looks like an LLVM label fragment (lowercase
# alphabetic + dot or starting with `.str`/`llvm.`/`__axle`). The
# capture is intentionally narrow to avoid flagging diagnostic
# messages, which start with a space or capital.
PATTERN='format!\("(\.str|llvm\.|__axle|[a-z]+\.[a-z._]+)\.\{'

found_any=0

while IFS= read -r file; do
    if [[ "$file" == "$LABELS_FILE" ]]; then
        continue
    fi
    line_hits=$(grep -nE "$PATTERN" "$file" || true)
    if [[ -z "$line_hits" ]]; then continue; fi

    test_start=$(test_boundary_line "$file")

    while IFS= read -r hit; do
        line_no=$(echo "$hit" | cut -d: -f1)
        if (( line_no < test_start )); then
            echo "[FORBIDDEN] ${file}:${line_no}: ${hit#*:}" >> "$HITS"
            found_any=1
        fi
    done <<< "$line_hits"
done < <(find "$TARGET_DIR" -name '*.rs' -type f)

if (( found_any == 1 )); then
    echo "Inline LLVM-label format!() calls found in codegen:"
    cat "$HITS"
    echo
    echo "Add a `pub fn ll_*(…) -> String` factory in"
    echo "crates/axle_codegen/src/labels.rs and route the call site"
    echo "through it. Inline label formatting bypasses the central"
    echo "label table and is rejected by CI."
    exit 1
fi

echo "OK: no inline LLVM-label format!() calls under ${TARGET_DIR}."
