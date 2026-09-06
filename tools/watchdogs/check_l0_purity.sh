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

# Forbidden identifiers: the Axle domain crates and their signature types.
# A kernel crate that names any of these has leaked policy into mechanism.
#
# `Hir[A-Za-z]*` rather than a list of exact names, and no closing `\b`. The
# earlier pattern anchored both ends of every name, so `\bHirExpr\b` did NOT
# match `HirExprKind` — `K` is a word character. Across sema and codegen the
# uncaught spellings are the DOMINANT ones (`HirExprKind` 5886 against
# `HirExpr` 3823; `HirStmtKind` 3088 against `HirStmt` 1968), and
# `HirFunction`, `HirBlock` and `HirLocal` were not listed at all. The gate was
# proving R-09 over the one name whose bare form happened to fire.
#
# `axle_codegen` joins the crate list because the manifest check below already
# refuses it, and the two halves disagreeing about what R-09 forbids is drift
# of its own.
FORBIDDEN_CRATES='axle_(hir|ast|sema|parser|lexer|codegen|runtime|stdlib|project|cli|lsp)'
FORBIDDEN='axle_hir|axle_ast|axle_sema|axle_parser|axle_lexer|axle_codegen|Hir[A-Za-z]*|AxleType'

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
    #
    # EVERY dependency table, and the table-header spelling too. Cargo writes
    # the same edge four ways — `[dependencies]`, `[dev-dependencies]`,
    # `[build-dependencies]` and `[target.'cfg(windows)'.dependencies]` — and
    # it also accepts `[dependencies.axle_hir]`, where the crate is the table's
    # NAME and never starts a line inside it. A window opened only on
    # `^[dependencies]` reads all of those as absent, and the platform-table
    # form is exactly how this repository introduces OS-specific code (see
    # check_platform_cross.sh).
    if [[ -f "$manifest" ]]; then
        bad_dep=$(awk -v crates="$FORBIDDEN_CRATES" '
            /^[[:space:]]*\[/ {
                in_deps = ($0 ~ /dependencies\][[:space:]]*$/)
                if ($0 ~ ("dependencies\\." crates "\\]")) {
                    print
                    in_deps = 0
                }
                next
            }
            in_deps && $0 ~ ("^[[:space:]]*" crates "[[:space:]]*=") { print }
        ' "$manifest" || true)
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
