#!/usr/bin/env bash
# CONV-001, read at the CALL — no `axle_codegen` call to an `axle_hir`
# function that derives a fact from an `&HirExpr`.
#
# The sibling gates ask where a helper is *declared*: no `HirVisit` impl in
# codegen, no HIR reachable outside `hir_codegen/read/`. A helper hosted in
# `axle_hir` passes all of them and is still codegen deriving a fact from HIR
# shape when codegen calls it. `PointerNullability::of_operand(inner)` was
# exactly that — a `fn(&HirExpr) -> verdict` in L0, called from
# `alloc/transitions.rs`, deciding whether a refcount decrement keeps its null
# guard. Two answers to one question, one of them taken at emission.
#
# So this gate reads the direction the others do not: it collects the names
# `axle_hir` declares as `pub fn <name>(… : &HirExpr …)` and rejects a call to
# any of them from `axle_codegen` production code.
#
# The list is **derived, never carried**. A hand-kept list of forbidden names
# is the same failure one level up: the day a new `fn(&HirExpr) -> fact` is
# added to `axle_hir`, a list would not know about it and the gate would report
# OK over the very drift it exists to catch.
#
# A function taking `&HirType` is deliberately not collected. A type is data
# codegen must read to choose its LLVM types; a *shape* is a fact sema states.
# That is the whole line CONV-001 draws, and it is drawn here on the parameter.
#
# Tolerated: `#[cfg(test)]` modules and `tests/` directories.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/watchdogs/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
HIR_DIR="${ROOT}/crates/0-base/axle_hir/src"
CODEGEN_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

if [[ ! -d "$HIR_DIR" || ! -d "$CODEGEN_DIR" ]]; then
    echo "OK: nothing to scan (axle_hir or axle_codegen absent)."
    exit 0
fi

# Every `pub fn` in axle_hir whose signature mentions `&HirExpr`. The
# signature may wrap across lines after rustfmt, so the file is joined and the
# match runs over `pub fn name( … )` up to the first `)`.
shape_fns=$(
    find "$HIR_DIR" -name '*.rs' -print0 \
        | xargs -0 cat 2>/dev/null \
        | tr '\n' ' ' \
        | grep -oE 'pub fn [a-z_][a-z0-9_]*\([^)]*&(crate::|axle_hir::)?HirExpr' \
        | sed -E 's/^pub fn ([a-z_][a-z0-9_]*)\(.*/\1/' \
        | sort -u
)

if [[ -z "$shape_fns" ]]; then
    echo "OK: axle_hir declares no fn taking &HirExpr — nothing to forbid."
    exit 0
fi

found=0
while IFS= read -r fn; do
    [[ -z "$fn" ]] && continue
    hits=$(scan_production_hits "\\b${fn}\\(" "${CODEGEN_DIR}" || true)
    [[ -z "$hits" ]] && continue
    if [[ $found -eq 0 ]]; then
        echo "axle_codegen calls an axle_hir fact-from-&HirExpr helper:"
        found=1
    fi
    printf '%s\n' "$hits" | sed -E "s/^([^:]+:[0-9]+):/[FORBIDDEN ${fn}] \\1: /"
done <<< "$shape_fns"

if [[ $found -eq 1 ]]; then
    echo
    echo "Hosting the helper in L0 does not make the call legal: reading a"
    echo "fact off an HirExpr at emission is codegen deciding what sema"
    echo "decided (CONV-001). Stamp the verdict on the node in the pass that"
    echo "builds it and read the field here."
    exit 1
fi

echo "OK: axle_codegen derives no fact from an &HirExpr."
