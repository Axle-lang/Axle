#!/usr/bin/env bash
# Reject a raw `.alloca(` anywhere in codegen except the entry-block helper.
#
# Every stack allocation in a generated Axle function MUST live in the
# function's entry block: LLVM's `mem2reg` only promotes entry allocas to SSA,
# and an alloca dropped inside a loop body re-allocates a fresh slot per
# iteration — after enough iterations the process overflows its stack. The one
# correct spot is `ProgramCodegen::build_entry_alloca` (`alloc/stack.rs`),
# which routes through the kernel's `FnBuilder::alloca_in_entry`. Any other
# `cg.ir().alloca(…)` is a wrong-block hazard: use `build_entry_alloca`.
#
# (`alloca_in_entry` itself does NOT match the pattern — the char after
# `alloca` is `_`, not `(`.)
#
# Tolerated locations:
#   * `crates/axle_codegen/src/hir_codegen/alloc/stack.rs` (the canonical home).
#   * `tests/` directories and `tests.rs` / `*_tests.rs` files.
#   * `src/tests/` subdirectories and inline test modules.
#   * comment lines.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/axle_codegen/src"

# A raw alloca call (`.alloca(`), not the entry-block helper (`.alloca_in_entry(`).
PATTERN='\.alloca\('

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0
if [[ -d "$TARGET" ]]; then
    while IFS= read -r file; do
        base=$(basename "$file")
        if [[ "$base" == "tests.rs" || "$base" == *"_tests.rs" ]]; then
            continue
        fi
        if [[ "$file" == *"/src/tests/"* || "$file" == *"/alloc/stack.rs" ]]; then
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
    echo "raw '.alloca(' found outside the entry-block helper:"
    cat "$HITS"
    echo
    echo "Every alloca must live in the function entry block — use"
    echo "'cg.build_entry_alloca(ty, name)' (alloc/stack.rs), which routes"
    echo "through the kernel's 'FnBuilder::alloca_in_entry'. A body-positioned"
    echo "alloca re-allocates per loop iteration and overflows the stack."
    exit 1
fi

echo "OK: no raw '.alloca(' outside the entry-block helper in axle_codegen."
