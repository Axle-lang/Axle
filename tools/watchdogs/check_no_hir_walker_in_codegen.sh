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
#   * The ALLOWLIST below: predicates that read **stamped scalar fields**
#     off a declaration and derive nothing from its shape. Each carries the
#     fields it reads, so a body that started walking would no longer match
#     its own justification.
#
# The scan runs over JOINED signatures (`lib/signatures.sh`), never over raw
# lines. rustfmt breaks a signature past its width, so a one-line pattern is
# looking for a shape the formatter is free not to produce — and real
# predicates were living in exactly that hole while this gate reported OK.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/watchdogs/lib/signatures.sh
source "${SCRIPT_DIR}/lib/signatures.sh"

ROOT="${1:-$(pwd)}"
TARGET_DIR="${ROOT}/crates/3-codegen/axle_codegen/src"

# Match a fn signature taking an HIR node ref
# (&HirExpr/Block/Stmt/Parameter/Local/Field/Function) and returning
# bool / Option / u64 / u32 / usize / String — the "fact extraction"
# return-type family. Result<...> (lowering) is intentionally absent.
# `&axle_hir::HirExpr` is the same signature as `&HirExpr`, so the node name is
# matched with an optional path in front of it. Without that, qualifying the
# type was enough to leave the gate looking for nothing — the failure this whole
# suite exists to prevent.
#
# Unanchored, because what it reads is a `path:line:signature` record rather
# than a source line — the visibility prefix a `^…(pub…)?` anchor was there to
# absorb is simply part of the text now.
# The reference may carry a lifetime (`&'h HirFunction`), which the crate
# already spells on several parameters; a pattern that did not admit it would
# be looking for a shape the reader is free not to produce.
PATTERN='(^|[^A-Za-z0-9_])fn [a-zA-Z_][a-zA-Z0-9_]*\b[^(]*\([^)]*&('"'"'[a-z_]+[[:space:]]+)?([a-zA-Z_][a-zA-Z0-9_]*::)*Hir(Expr|Block|Stmt|Parameter|Local|Field|Function)[^)]*\)[[:space:]]*->[[:space:]]*(bool|Option|u64|u32|usize|String)\b'

# One entry per tolerated predicate, with the stamped fields it reads. The
# ban is on the *signature*, because that is what makes shape-derivation
# writable; a predicate over three stamped scalars is not that, and naming
# the fields is what keeps the exemption checkable.
ALLOWLIST=(
    'should_skip_body_emission'  # is_native, is_template_body
    'is_replicated'              # inline_hint, c_export, is_program_entry
    'emits_a_body'               # is_native, is_template_body
    'is_fastcc_eligible'         # is_native, is_program_entry, kind, read::function::address_taken
    'has_internal_linkage'       # id (an index into the unit's role table), plus the build's own linkage knob — no shape read
    'inlined_field'              # read::class::inline_fields — CONV-002's declared addressing unpacker
)

found=0
while IFS= read -r line; do
    file="${line%%:*}"
    rel="${file#"$ROOT/"}"
    case "$rel" in
        */tests/*|*tests.rs|*/test_*.rs) continue ;;
    esac
    listed=0
    for allowed in "${ALLOWLIST[@]}"; do
        case "$line" in *"fn ${allowed}("*) listed=1; break ;; esac
    done
    [[ $listed -eq 1 ]] && continue
    echo "$rel: ${line#*:}"
    found=1
done < <(signature_stream "$TARGET_DIR" | grep -E "$PATTERN")

if [[ $found -ne 0 ]]; then
    echo
    echo "Codegen functions that extract a fact from an HIR ref are"
    echo "violations of 'codegen reads, sema decides'. Stamp the fact"
    echo "on a HIR field via a sema analysis and read the field at"
    echo "lowering time. See CONV-001."
    exit 1
fi
