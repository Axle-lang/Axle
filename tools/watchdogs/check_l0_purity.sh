#!/usr/bin/env bash
# R-09 — L0 kernel purity.
#
# The L0 kernel crates (`axle_sema_kernel`, `axle_codegen_kernel`) are
# language-agnostic mechanism: a pass scheduler, a fixpoint engine, an
# LLVM IR builder. They must never reference the HIR, the AST, or any
# Axle policy type — the whole point of extracting them is that the
# mechanic is reusable and testable in isolation from Axle's semantics.
#
# This gate greps their sources for forbidden references. `inkwell` is
# allowed (the IR builder needs it); Axle domain types are not.
#
# Behaviour: any hit → print it, exit 1. No hits → "OK", exit 0.

set -euo pipefail

ROOT="${1:-$(pwd)}"
CRATES_DIR="${ROOT}/crates"

# The L0 kernel crates whose sources must stay Axle-agnostic.
L0_CRATES=(
    axle_sema_kernel
    axle_codegen_kernel
)

# Forbidden identifiers: the Axle domain crates and their signature
# types. A kernel crate that names any of these has leaked policy into
# mechanism.
FORBIDDEN='axle_hir|axle_ast|axle_sema|axle_parser|axle_lexer|HirProgram|HirExpr|HirStmt|HirType|AxleType'

EXIT=0
MATCHED_CRATES=0

for crate in "${L0_CRATES[@]}"; do
    # Resolve by search, not fixed depth: kernels live under a subsystem dir
    # (`crates/<N-layer>/<crate>/`), so a flat `crates/<crate>/src` path misses
    # them and the gate no-ops to green (the reorg drift the tripwire catches).
    manifest=$(find "$CRATES_DIR" -maxdepth 3 -type f -path "*/${crate}/Cargo.toml" | head -n1)
    [[ -n "$manifest" ]] || continue
    src="$(dirname "$manifest")/src"
    [[ -d "$src" ]] || continue
    MATCHED_CRATES=$((MATCHED_CRATES + 1))

    # Cargo.toml dependency check: only axle_common (+ inkwell for the
    # codegen kernel) may appear.
    if [[ -f "$manifest" ]]; then
        bad_dep=$(awk '/^\[dependencies\]/{p=1;next} /^\[/{p=0} p' "$manifest" \
            | grep -E '^[[:space:]]*axle_(hir|ast|sema|parser|lexer|codegen|runtime|stdlib|project|cli|lsp)\b' || true)
        if [[ -n "$bad_dep" ]]; then
            echo "[L0 PURITY] ${crate}/Cargo.toml depends on a non-L0/L1 crate:"
            echo "$bad_dep"
            EXIT=1
        fi
    fi

    # Source reference check — code only. Doc/line comments may name the
    # consumer crate in prose (e.g. "the mechanism `axle_sema` builds on"),
    # which is documentation, not a dependency; comment-only lines are
    # stripped before the scan. The Cargo.toml gate above is the hard
    # dependency check.
    for f in $(grep -rlE "\b(${FORBIDDEN})\b" "$src" || true); do
        code_hits=$(grep -nE "\b(${FORBIDDEN})\b" "$f" | grep -vE '^[0-9]+:[[:space:]]*//' || true)
        if [[ -n "$code_hits" ]]; then
            echo "[L0 PURITY] ${crate}/src references an Axle domain type (R-09) in ${f}:"
            echo "$code_hits"
            EXIT=1
        fi
    done
done

# Tripwire: if neither kernel resolved, the gate scanned nothing and its green
# certifies R-09 over zero crates. Fail loudly on such a path drift.
if (( MATCHED_CRATES == 0 )); then
    echo "FAIL: L0-purity gate matched no kernel crates — crate-path drift (expected crates/<layer>/<kernel>/src)."
    exit 1
fi

if (( EXIT == 0 )); then
    echo "OK: L0 kernel crates reference no Axle domain type (R-09) (${MATCHED_CRATES} kernels checked)."
fi

exit "$EXIT"
