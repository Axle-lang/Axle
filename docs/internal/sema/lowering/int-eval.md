# Compile-time integer evaluator

**What this page covers.** `try_eval`, the HIR-level folder of a pure literal
integer expression, and the inclusive range of each integer type: what
each answers, who calls it, why the width rules are what they are, and how it
differs from the two other constant evaluators.

`crates/2-sema/axle_sema_core/src/int_eval.rs` sits beside the
sema families, because the lowering and the `const_fold` pass both read it. It folds a pure literal
integer expression into a single `i128` value, and reports the inclusive range
of each integer type. Both are `i128`-valued so every integer width, `u64`
included, fits the carrier.

The range is a question about a type, so it is asked of the type:

| Piece | Answers | Returns |
|---|---|---|
| `try_eval(expr)` (`mod.rs`) | the value of the expression tree | `Option<i128>`: `None` for anything that depends on a binding, calls a function, or overflows / divides by zero during the fold. `None` means "we can't say", not "the program is fine". |
| `HirType::int_range` (`axle_hir_core/src/ty/numeric/range.rs`) | the inclusive `(min, max)` of an integer type | `None` for a non-integer: no constraint to check |
| `HirType::admits_integer(value)` (same file) | whether the value is in that range | `true` for a non-integer (no constraint) |

Both range methods are one line over `axle_common::IntKind`, the single
description of what an integer type means to a value, so the window here and
the window every other phase reasons against cannot come apart.

## Used for

| # | Caller | Use |
|---|---|---|
| 1 | `var_decl::check_const_overflow` | a **bitwise** constant initialiser (`let x : i8 = 5 << 5;`) is folded with `try_eval` and refused with `E0001` (`const_int_overflow`) when it does not `fit` the slot. A bare literal and an arithmetic fold are skipped: they are range-checked upstream (`leaves::literals::int_literal_with_target`, `binary::arith::check`), so reporting them again would repeat the same value, type and span |
| 2 | `const_fold` HIR pass | replaces a foldable integer-typed `HirExpr` with a single `IntLiteral`, gated on `try_eval` succeeding and the result `fit`ting the node's type; also records a `const` / never-written local initialiser through `try_eval` so later reads substitute the literal |
| 3 | `binary::arith`, `leaves::literals` | `HirType::int_range` bounds-checks literal operands and literals (`E0001`, `int_literal_out_of_range`) |
| 4 | Vector lane and shape indices | the vector builtins fold a lane index or a shuffle shape element with `try_eval` (`expr/dispatch/calls/intrinsics/vector_builtins/lane.rs` and `shape.rs`); a value that does not fold is refused there rather than guessed at |

## Evaluable (what `try_eval` folds)

| Form | Operators |
|---|---|
| Integer literal | `HirExprKind::IntLiteral` |
| Unary | negation `-expr` |
| Arithmetic binary | `+`, `-`, `*`, `/`, `%` |
| Bitwise / shift binary | `&`, `\|`, `^`, `<<`, `>>`, `>>>` |

Each nested operation is width-checked against the type it is computed in
(`unified_ty` for arithmetic, the node type for a bitwise, shift or negation
node). An intermediate value that would wrap at runtime makes the whole fold
return `None`, because folding the tree to a constant would contradict the
running program: `(100000 * 100000) / 100000` over `i32` is `14100` on the
machine, not the `100000` an unchecked `i128` fold would yield.

A `/` or `%` by zero (also the `MIN / -1` pair) yields `None`. So does a shift
whose count is negative or at or past the **operand type's own width**: the
width comes from the node's integer kind, and a node with no integer type has
nothing to fold against. `<<` drops the bits that leave the width, as the
instruction does (`1 << 31` over `i32` is the sign bit); `>>>` masks to the
operand's width first and shifts zeros in.

The **outermost** result is returned unchecked: `try_eval(100 + 100)` yields
`200`, and the caller range-checks it against its target type.

## Not evaluable

`try_eval` folds every variant not listed above to `None`; a new foldable
variant gets an explicit arm.

- Comparisons, `??`, the ternary `c ? a : b`
- References to a binding or a field: locals, params, a file-scope `const NAME`
- Function calls, `new T(...)`

The `const_fold` pass substitutes a `const` local, a never-written `var`,
and an integer global with its literal *before* it calls `try_eval`, so by then
the reference is a literal and the enclosing tree folds. `try_eval` itself never
reads a binding.

## Two other evaluators, deliberately distinct

| Evaluator | Folds | Why separate |
|---|---|---|
| `Expression::const_int` (`axle_ast`, `expression/const_int.rs`) | enum discriminant initialisers, over the **AST** | a discriminant is read before expressions become HIR, by enum lowering and by the stdlib build, which exports the same tags |
| `global_const_eval` (`hir_builder/pre_passes/global_const_eval.rs`) | top-level `const` / `let` and class `static` initialisers, producing a typed `FoldedConst` (integer, float, bool) | it runs while pass 1 reserves ids, and follows the typing a local binding applies |

### `const_int` versus `try_eval`

- It folds the **AST** (`axle_ast::expression::BinaryOp` / `UnaryOp`) on the `i128` carrier
  its signature returns. `try_eval` folds **HIR** (`ArithOp` / `BitOp` /
  `UnaryOp`) after lowering. The two op-enum shapes differ, so a single shared
  folder is not possible.
- **Width policy differs.** `const_int` evaluates the whole expression in
  `i128` and validates only the *final* value against the backing width
  (`HirType::admits_integer`); intermediate sub-terms are not reduced to the backing width.
  This is sound because the discriminant *is* the constant baked into the tag —
  there is no runtime re-evaluation that could diverge, unlike `try_eval`'s
  runtime-wrap concern.
- It also folds `~`, and its shift counts are bounded by the carrier (`i128`),
  not by a type width; it has no `>>>`. A left shift that loses a bit (`2 << 127`)
  is refused, since no type narrower than the carrier would have caught it.

Both share the same checked discipline (overflow / div-by-zero → `None`), so
they agree on which expressions are foldable at all.

## See also

- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — range propagation
- [`../transforms/arithmetic-folds.md`](../transforms/arithmetic-folds.md) — the `const_fold` HIR pass that consumes `try_eval`
