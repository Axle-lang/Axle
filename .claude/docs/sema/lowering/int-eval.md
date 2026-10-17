# Compile-time integer evaluator

`hir_builder/int_eval/` (split into `mod.rs` + `limits.rs`) — folds a
pure literal integer expression into a single `i128` value, and reports
the inclusive range of each signed integer type.

The two pieces are kept separate so each can be tested and reused on its
own:

- `try_eval(expr) -> Option<i128>` (`mod.rs`) — folds the expression tree,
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
4. **Lane and shape indices** — the vector builtins fold a lane index or a
   shuffle shape element with `try_eval`
   (`expr/dispatch/calls/intrinsics/vector_builtins/lane.rs` and `shape.rs`);
   a value that does not fold is refused there rather than guessed at.

## Evaluable (what `try_eval` folds)

- Integer literals (`HirExprKind::IntLiteral`)
- Unary negation (`-expr`)
- Arithmetic binary: `+`, `-`, `*`, `/`, `%`
- Bitwise / shift binary: `&`, `|`, `^`, `<<`, `>>`, `>>>`

Each nested operation is width-checked against the type it is computed in
(`unified_ty` for arithmetic, the node type for a bitwise, shift or negation
node). An intermediate value that would wrap at runtime makes the whole fold
return `None`, because folding the tree to a constant would contradict the
running program. A `/` or `%` by zero, or a shift amount outside `0..64`,
also yields `None`.

The **outermost** result is returned unchecked: `try_eval(100 + 100)` yields
`200`, and the caller range-checks it against its target type.

## Not evaluable

- Comparisons, `??`, the ternary `c ? a : b`
- References to a file-scope `const NAME`, locals, params, field access
- Function calls, `new T(...)`
- Anything that reaches a binding

## Enum discriminants use a separate evaluator

Enum discriminant initializers are const-folded by `eval_const_int` in
`type_def/enum_.rs`, **not** by `try_eval`. The two are deliberately
distinct and kept in lockstep by this note:

- `eval_const_int` folds the **AST** (`axle_ast::BinaryOp` / `UnaryOp`) on
  the `i128` carrier its signature returns. Folding the AST is needed because enum lowering runs
  in the type-def phase — before expressions become HIR and with no function
  context. `try_eval` folds **HIR**
  (`ArithOp` / `BitOp` / `UnaryOp`) after lowering. The two op-enum shapes
  differ, so a single shared folder is not possible.
- **Width policy differs.** `eval_const_int` evaluates the whole
  expression in `i128` and validates only the *final* value against the
  backing width (`limits::fits`); intermediate sub-terms are not reduced to
  the backing width. This is sound because the discriminant *is* the
  constant baked into the tag — there is no runtime re-evaluation that
  could diverge, unlike `try_eval`'s runtime-wrap concern.

Both share the same checked discipline (overflow / div-by-zero /
out-of-range shift → `None`), so they agree on which expressions are
foldable at all.

## See also

- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — range propagation
- [`../transforms/arithmetic-folds.md`](../transforms/arithmetic-folds.md) — the `const_fold` HIR pass that consumes `try_eval`
