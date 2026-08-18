#!/usr/bin/env bash
# Reject `match &expr.kind` outside declared dispatchers.
#
# Matching on `HirExprKind` / `HirStmtKind` to decide an emission
# shape is the canonical "codegen reads, sema decides" violation.
# The legitimate dispatchers — the canonical entry points that route
# every variant — are explicitly whitelisted ; anywhere else, a
# `match &foo.kind` is codegen taking a shape-based decision that
# should live in sema.
#
# Whitelisted files are the canonical dispatchers, plus the
# emission-routing helpers (`assignment::mod`, `mem::index::{gep,
# receiver}`, `concurrency::spawn`, `loops::range`, `expr::args`,
# `read::place`) that unpack a specific variant for an addressing /
# lowering path. Adding a new file to the whitelist is allowed if and only
# if it's a declared variant unpacker or a routing dispatcher — never to
# silence a violation.
#
# See CONV-002.

set -uo pipefail

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

PATTERN='match &[a-z][a-zA-Z0-9_]*\.kind\b|matches!\(&[a-z][a-zA-Z0-9_]*\.kind\b'

# Canonical dispatchers + variant unpackers used at emission time.
WHITELIST=(
    'crates/3-codegen/axle_codegen/src/hir_codegen/expr/dispatcher.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/stmt/dispatcher.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/assignment/mod.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/concurrency/spawn.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/gep.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/mem/index/receiver.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/loops/range/compare.rs'
    'crates/3-codegen/axle_codegen/src/hir_codegen/expr/args.rs'
    # A declared variant unpacker in the reading surface: recovers the
    # (class, field) pair a stamped layout decision is keyed on, from the
    # single `HirExpr` a statement lowerer is handed. Decides nothing — the
    # answer comes from `inline_fields`.
    'crates/3-codegen/axle_codegen/src/hir_codegen/read/place.rs'
)

found=0
while IFS= read -r line; do
    file="${line%%:*}"
    rel="${file#"$ROOT/"}"
    case "$rel" in
        */tests/*|*tests.rs|*/test_*.rs) continue ;;
    esac
    # Whitelist check.
    skip=0
    for w in "${WHITELIST[@]}"; do
        if [[ "$rel" == "$w" ]]; then
            skip=1
            break
        fi
    done
    [[ $skip -eq 1 ]] && continue
    echo "$rel: ${line#*:}"
    found=1
done < <(grep -rEn "$PATTERN" "$TARGET_DIR" 2>/dev/null)

if [[ $found -ne 0 ]]; then
    echo
    echo "Matching on HirExprKind / HirStmtKind outside the declared"
    echo "dispatchers is a shape-based decision that belongs in sema."
    echo "Either move the decision into a sema analysis (stamp a"
    echo "HIR field) and read the field here, or add this file to"
    echo "the dispatcher whitelist with a one-line justification."
    exit 1
fi
