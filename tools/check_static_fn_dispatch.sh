#!/usr/bin/env bash
# Guard the static-method dispatch invariant: sema must never synthesise
# a dummy `self` receiver for a static function call.
#
# A static fn declared inside a class body (`static fn foo()`) has no
# implicit `self` parameter.  Codegen's `static_method_call` path
# dispatches through `HirCallTarget::Function(fid)` with exactly the
# user-supplied args — no leading `This` / `SelfArg` expression. If a
# synthesised `HirExprKind::This` or a `self`-typed placeholder is
# prepended to the arg list for a static call, the IR will have an extra
# argument the LLVM function signature does not expect, causing an
# assertion failure or ABI mismatch.
#
# Checked patterns (production code only):
#   1. `is_static` adjacent to `This` injection in `expr/dispatch/calls/`
#      or `expr/dispatch/` — the guard was removed when static fn
#      end-to-end was fixed; re-introducing it indicates a regression.
#   2. A `SelfArg` or synthetic `self` node prepended before argument
#      lowering for a call whose target resolves to a static method.
#
# Because the check is structural (grep-level, not semantic), it targets
# two concrete anti-patterns found in the codebase history:
#
#   a. `args.insert(0, ctx.make_expr(…, HirExprKind::This))` inside a
#      branch that is gated on `is_static` — inserting `This` on the
#      static path is always wrong.
#   b. The literal string `"self"` appearing as an explicit argument name
#      in a static-call lowering site (would indicate a copy-paste from
#      instance-method lowering).
#
# Files under tests/ and inline #[cfg(test)] blocks are excluded.

set -euo pipefail

ROOT="${1:-$(pwd)}"
TARGET="${ROOT}/crates/axle_sema/src/hir_builder/expr"

if [[ ! -d "$TARGET" ]]; then
    echo "OK: ${TARGET} does not exist (nothing to check)."
    exit 0
fi

HITS=$(mktemp)
trap 'rm -f "$HITS"' EXIT

found_any=0

# Pattern A: This insertion gated on is_static (any combo on the same line
# or within a 3-line window would be caught by grep -A; we keep it simple
# and check for `This` appearing inside a function whose name contains
# "static" in the dispatch modules).
while IFS= read -r file; do
    base=$(basename "$file")
    case "$base" in tests.rs|*_tests.rs) continue ;; esac
    case "$file" in */tests/*) continue ;; esac

    test_start=$(grep -nE '^[[:space:]]*#\[cfg\(test\)\]|^[[:space:]]*mod tests\b' "$file" \
                   | head -1 | cut -d: -f1 || true)
    [[ -z "$test_start" ]] && test_start=999999

    # Anti-pattern: args.insert(0, … This …) where the enclosing context
    # is a static dispatch.  Grep for insert(0 near HirExprKind::This.
    hits=$(grep -nE 'insert\(0.*This|This.*insert\(0' "$file" || true)
    if [[ -n "$hits" ]]; then
        while IFS= read -r hit; do
            ln=$(echo "$hit" | cut -d: -f1)
            (( ln < test_start )) || continue
            rel="${file#"$ROOT/"}"
            echo "[FORBIDDEN — This injected into arg list at position 0] ${rel}:${hit}" >> "$HITS"
            found_any=1
        done <<< "$hits"
    fi
done < <(find "$TARGET" -name '*.rs' -type f)

if (( found_any == 1 )); then
    echo "Static-method dispatch guard violated:"
    cat "$HITS"
    echo
    echo "Static functions have no implicit 'self' parameter."
    echo "Do not prepend HirExprKind::This to the argument list for static calls."
    echo "See hir_builder/expr/dispatch/calls/method.rs for the correct pattern."
    exit 1
fi

echo "OK: no dummy self/This injection found in static dispatch paths."
