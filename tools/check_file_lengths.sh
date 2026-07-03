#!/usr/bin/env bash
# Cap the size of production source files at 450 lines (excluding
# inline test modules and the `tests/` directories).
#
# Splitting beyond this threshold keeps each module focused on a
# single responsibility; the rule has driven the major splits already
# landed (`program.rs`, `visitor.rs`, `hir_dump.rs`, `render.rs`,
# `stdlib_metadata.rs`, `ty.rs`, `ops/mod.rs`, `pipeline.rs`).
#
# Counts only NON-test lines: everything before the first
# `#[cfg(test)] mod tests` / `mod tests` block. Files entirely
# devoted to tests (paths matching `*/tests/*`, `*tests.rs`) are
# skipped.
#
# A known-organic allowlist exempts files that are dense data tables
# (ABI constants, label strings, native FFI shims) where splitting
# would just move the same data around without improving cohesion.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"

ROOT="${1:-$(pwd)}"
THRESHOLD=450

# Paths matching any of these patterns are exempt. Keep the list
# short and justified — every entry is technical debt deferred.
ORGANIC_ALLOWLIST=(
    'crates/axle_common/src/abi.rs'           # ABI constants table
    'crates/axle_codegen/src/labels.rs'       # LL_* string constants
    'crates/axle_runtime/src/arena.rs'        # allocator impl
    'crates/axle_stdlib/build.rs'             # build pipeline
    'crates/axle_stdlib/native/system/process.rs'  # process-spawn shim — platform branches, split tracked in ledger
    'crates/axle_stdlib/build_modules/metadata.rs'  # stdlib metadata table — dense, no natural split
    'crates/axle_hir/src/stdlib_metadata/types.rs'  # stdlib metadata schema — cohesive export struct definitions, no natural split
    'crates/axle_bench/src/runner.rs'         # benchmark harness
    'crates/axle_sema/src/pretty/hir_dump/expr.rs'  # one render arm per HirExprKind — flat dispatcher, no natural split
    'crates/axle_codegen/src/error/msg/invariants.rs'  # internal-invariant + unsupported message table — flat, no natural split
    'crates/axle_hir/src/program/function.rs'  # the HirFunction struct definition — cohesive field set, no natural split
    'crates/axle_sema/src/hir_builder/ctx/lower_ctx.rs'  # the LowerCtx state container — cohesive lowering state, no natural split
    'crates/axle_hir/src/ty/classify.rs'      # one enumerated verdict per HirType variant per predicate — flat predicate table, no natural split
    'crates/axle_sema/src/hir_passes/escape/arena/escape.rs'  # frame-escape walker + the rustfmt-expanded exhaustive HirExprKind no-op enumeration (compile-forced arena-UAF guard) — the overage is a flat variant list, no cohesion split
    'crates/axle_codegen_kernel/src/builder/ops.rs'  # kernel FnBuilder op-wrapper collection — cohesive one-statement wrappers over inkwell, split only arbitrarily
)

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0

while IFS= read -r file; do
    rel="${file#"$ROOT/"}"
    # Skip dedicated test files / dirs.
    case "$rel" in
        */tests/*|*tests.rs|*/test_*.rs) continue ;;
    esac
    # Skip allowlisted organic files.
    skip=0
    for pat in "${ORGANIC_ALLOWLIST[@]}"; do
        case "$rel" in
            *"$pat"*) skip=1; break ;;
        esac
    done
    if (( skip == 1 )); then continue; fi

    total=$(wc -l < "$file")
    test_start=$(test_boundary_line "$file")
    if (( test_start > total )); then
        prod_lines=$total
    else
        prod_lines=$((test_start - 1))
    fi

    if (( prod_lines > THRESHOLD )); then
        echo "${prod_lines} ${rel}" >> "$HITS"
        found_any=1
    fi
done < <(find "${ROOT}/crates" -name '*.rs' -type f)

if (( found_any == 1 )); then
    echo "Files over ${THRESHOLD} production lines (excluding inline tests):"
    sort -rn "$HITS" | awk '{printf "  %5d  %s\n", $1, $2}'
    echo
    echo "Split the file into focused submodules or, if the bulk is a"
    echo "data table with no natural cohesion split, add the path to"
    echo "ORGANIC_ALLOWLIST in this script with a one-line justification."
    exit 1
fi

echo "OK: every production file ≤ ${THRESHOLD} non-test lines."
