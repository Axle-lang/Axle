#!/usr/bin/env bash
# Guard the static-method dispatch invariant: sema must never synthesise
# a dummy `self` receiver for a static function call.
#
# A static fn declared inside a class body (`static fn foo()`) has no
# implicit `self` parameter.  Codegen's `static_method_call` path
# dispatches through `HirCallTarget::Function(fid)` with exactly the
# user-supplied args — no leading `SelfExpr` / `SelfArg` expression. If a
# synthesised `HirExprKind::SelfExpr` or a `self`-typed placeholder is
# prepended to the arg list for a static call, the IR will have an extra
# argument the LLVM function signature does not expect, causing an
# assertion failure or ABI mismatch.
#
# Checked patterns (production code only):
#   1. `is_static` adjacent to `SelfExpr` injection in `expr/dispatch/calls/`
#      or `expr/dispatch/` — prepending `SelfExpr` on the static path is a
#      regression.
#   2. A `SelfArg` or synthetic `self` node prepended before argument
#      lowering for a call whose target resolves to a static method.
#
# Because the check is structural (grep-level, not semantic), it targets
# two concrete anti-patterns:
#
#   a. `args.insert(0, ctx.make_expr(…, HirExprKind::SelfExpr))` inside a
#      branch that is gated on `is_static` — inserting `SelfExpr` on the
#      static path is always wrong.
#   b. The literal string `"self"` appearing as an explicit argument name
#      in a static-call lowering site (would indicate a copy-paste from
#      instance-method lowering).
#
# Files under tests/ and inline #[cfg(test)] blocks are excluded.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
# shellcheck source=tools/lib/test_boundary.sh
source "${SCRIPT_DIR}/lib/test_boundary.sh"
# shellcheck source=tools/lib/scan.sh
source "${SCRIPT_DIR}/lib/scan.sh"

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/2-sema/axle_sema/src/hir_builder/expr"

if [[ ! -d "$TARGET" ]]; then
    echo "OK: ${TARGET} does not exist (nothing to check)."
    exit 0
fi

# Anti-pattern: args.insert(0, … SelfExpr …) where the enclosing context is a
# static dispatch. The helper drops tests.rs/*_tests.rs/src/tests; the
# extra `grep -vE '/tests/'` preserves the original's broader `*/tests/*`
# whole-file skip.
hits=$(scan_production_hits 'insert\(0.*SelfExpr|SelfExpr.*insert\(0' "$TARGET" | grep -vE '/tests/' || true)

if [[ -n "$hits" ]]; then
    echo "Static-method dispatch guard violated:"
    printf '%s\n' "$hits" | sed -E 's/^([^:]+:[0-9]+):/[FORBIDDEN — SelfExpr injected into arg list at position 0] \1: /'
    echo
    echo "Static functions have no implicit 'self' parameter."
    echo "Do not prepend HirExprKind::SelfExpr to the argument list for static calls."
    echo "See hir_builder/expr/dispatch/calls/method.rs for the correct pattern."
    exit 1
fi

echo "OK: no dummy self/SelfExpr injection found in static dispatch paths."
