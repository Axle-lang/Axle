# Compile-time integer evaluator

`hir_builder/int_eval/` (split into `mod.rs` + `limits.rs`) — folds a
pure literal integer expression into a single `i64` value, and reports
the inclusive range of each signed integer type.

The two pieces are kept separate so each can be tested and reused on its
own:

- `try_eval(expr) -> Option<i64>` (`mod.rs`) — folds the expression tree,
  returning `None` for anything that depends on a binding, calls a
  function, or overflows / divides by zero during the fold. `None` means
  "we can't say", not "the program is fine".
- `limits::signed_range_of(ty)` / `limits::fits(value, ty)` (`limits.rs`)
  — the inclusive bounds of each signed integer HIR type so the caller
  can validate a folded value against a target type.

## Used for

1. **`let x : iN = const_expr`** — `var_decl::check_const_overflow` folds
   the initializer with `try_eval` and, when it `fits`, accepts; an
   overflowing constant (`let x : i8 = 100 + 100;`) emits `E0001`
   (`const_int_overflow`). A single integer literal is range-checked
   upstream at literal-lowering time (`leaves::literals`), so this path
   covers arithmetic over literals.
2. **`const_fold` HIR pass** — replaces a foldable `HirExpr` with a single
   `IntLiteral`, gated on `try_eval` succeeding and the result `fits`-ing
   the node's type.
3. **Range validation** — `binary::arith` and `leaves::literals` use
   `limits::signed_range_of` to bound-check literal operands.

## Evaluable (what `try_eval` folds)

- Integer literals (`HirExprKind::IntLiteral`)
- Unary negation (`-expr`)
- Arithmetic binary: `+`, `-`, `*`, `/`, `%`
- Bitwise / shift binary: `&`, `|`, `^`, `<<`, `>>`

Each arm uses checked arithmetic; a wrap, a `/` / `%` by zero, or a shift
amount outside `0..64` propagates `None`.

## Not evaluable

- Comparisons, `??`, the ternary `c ? a : b`
- References to a `const NAME`, locals, params, field access
- Function calls, `new T(...)`
- Anything that reaches a binding

## See also

- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — range propagation
- [`../transforms/arithmetic-folds.md`](../transforms/arithmetic-folds.md) — the `const_fold` HIR pass that consumes `try_eval`
