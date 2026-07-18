#!/usr/bin/env bash
# Reject HIR-walkers in axle_codegen production code.
#
# The pre-existing `check_no_hir_visit_in_codegen.sh` watchdog
# catches imports / impls of `HirVisit` / `HirVisitMut`. This script
# closes the side door : hand-rolled walkers that take an HIR ref
# and return a fact derived from a recursive shape inspection —
# `fn foo(&HirExpr) -> bool`, `fn bar(&HirBlock) -> Option<_>`,
# `fn baz(&HirStmt) -> u64`, etc. The node set also covers the
# per-binding nodes (`&HirParameter`, `&HirLocal`, `&HirField`,
# `&HirFunction`): a fact-extracting signature over one of those is
# the same drift channel — the structural decision belongs in a sema
# stamp, not a codegen predicate over the binding's shape.
#
# These signatures encode "codegen decided X from HIR shape" — the
# decision belongs in sema (stamped on the HIR node), with codegen
# reading the variant. This script holds that line.
#
# Tolerated:
#   * `#[cfg(test)]` modules and `tests/` directories.
#   * Lowering signatures (`-> Result<..., CodegenError>` /
#     `-> Result<BasicValueEnum<'ctx>, _>`) — those emit IR, not
#     facts.
#   * Builder methods that take `&HirBlock` to drive the build loop
#     and return `Result<()>`.

set -uo pipefail

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

# Match a fn signature taking an HIR node ref
# (&HirExpr/Block/Stmt/Parameter/Local/Field/Function) and returning
# bool / Option / u64 / u32 / usize / String — the "fact extraction"
# return-type family. Result<...> (lowering) is intentionally absent.
PATTERN='^[[:space:]]*(pub(\([^)]*\))?[[:space:]]+)?fn [a-zA-Z_][a-zA-Z0-9_]*\b[^(]*\([^)]*&Hir(Expr|Block|Stmt|Parameter|Local|Field|Function)[^)]*\)[[:space:]]*->[[:space:]]*(bool|Option|u64|u32|usize|String)\b'

found=0
while IFS= read -r line; do
    file="${line%%:*}"
    rel="${file#"$ROOT/"}"
    case "$rel" in
        */tests/*|*tests.rs|*/test_*.rs) continue ;;
    esac
    echo "$rel: ${line#*:}"
    found=1
done < <(grep -rEn "$PATTERN" "$TARGET_DIR" 2>/dev/null)

if [[ $found -ne 0 ]]; then
    echo
    echo "Codegen functions that extract a fact from an HIR ref are"
    echo "violations of 'codegen reads, sema decides'. Stamp the fact"
    echo "on a HIR field via a sema analysis and read the field at"
    echo "lowering time. See CONV-001."
    exit 1
fi
