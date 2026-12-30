# Compile-time integer evaluator

**What.** `try_eval`, the HIR-level folder of a pure literal integer expression, and the inclusive range of
each integer type.

**Why.** Lowering refuses a value its slot cannot hold and the `const_fold` pass folds: one evaluator with one
set of overflow rules keeps what is refused and what is folded from coming apart.

**How to read.** [Who calls it](#who-calls-it) says when it runs; [What folds](#what-folds) and
[When it answers `None`](#when-it-answers-none) give its contract. The
[other two evaluators](#two-other-evaluators) are separate on purpose.

## In the code

| Piece | File | Answers |
|---|---|---|
| `try_eval(expr)` | `crates/2-sema/axle_sema_core/src/int_eval.rs` | `Option<i128>`, the value of the tree |
| `HirType::int_range` | `crates/0-base/axle_hir_core/src/ty/numeric/range.rs` | the inclusive `(min, max)`; `None` for a non-integer |
| `HirType::admits_integer(value)` | same file | whether the value is in range; `true` for a non-integer |

- `i128` is the carrier, so every integer width, `u64` included, fits.
- Both range methods are one line over `axle_common::IntKind`, so the window here and the one every other phase
  reasons against cannot come apart.
- `None` means "we cannot say", never "the program is fine".

## Who calls it

```
  lowering (var_decl, vector builtins)          transform (const_fold)
        │  HIR of one expression                      │  whole program
        └──────────────▶ int_eval::try_eval ◀─────────┘
                              │ Option<i128>
                              ▼
                 caller range-checks against its own slot
```

| Caller | Use |
|---|---|
| `var_decl::check_const_overflow` | refuses a constant initialiser that does not fit its slot (E0001, `const_int_overflow`) |
| `const_fold` (`hir_passes/numeric/const_fold.rs`) | replaces a foldable integer `HirExpr` with one `IntLiteral` when the value fits (`try_fold_in_place`); records a local's initialiser so later reads substitute it |
| Vector builtins (`vector_builtins/lane.rs`, `arguments/shape.rs`) | a lane index or shuffle shape element must fold; otherwise it is refused |

**Which initialisers `check_const_overflow` looks at.** A bare `IntLiteral` and an `ArithBinary` are skipped:
`int_literal_with_target` and `binary::arith::check` already range-check them. What is left is mostly the
**bitwise** expression: `let x : i8 = 5 << 5;` is 160.

## What folds

| Form | Operators |
|---|---|
| Integer literal | `HirExprKind::IntLiteral` |
| Unary | negation `-expr` |
| Arithmetic binary | `+`, `-`, `*`, `/`, `%` — **the plain operator only** |
| Bitwise / shift binary | `&`, `\|`, `^`, `<<`, `>>`, `>>>` |

A wrapping, clamping or reporting arithmetic node is not folded (`plain_operands` asks
`exactness.meaning.is_the_operator()`): folding it as the plain operator would misreport a result outside the
width.

## Width rules

| Rule | Detail |
|---|---|
| Every **nested** result is checked | against the type it is computed in: `unified_ty` for arithmetic, the node type for bitwise, shift and negation |
| The **outermost** result is not | `try_eval(100 + 100)` yields `200`; the caller range-checks it against its target |
| Shifts need the operand's width | no integer kind, no fold; a count that is negative or at or past the width does not fold |
| `<<` wraps | bits leaving the width are dropped, as the instruction does (`1 << 31` over `i32` is the sign bit) |
| `>>>` is logical | masks to the operand's width, shifts zeros in, reads back at that type |

**Why nested results are checked.** Overflow wraps at run time: `(100000 * 100000) / 100000` over `i32` is
`14100` on the machine, not the `100000` an unchecked `i128` fold would give.

## When it answers `None`

- A read of a binding, field or file-scope `const`; a call; `new T(...)`.
- Comparisons, `??`, the ternary `c ? a : b`, and every other variant: a new foldable one needs its own arm.
- `/` or `%` by zero.
- `MIN % -1`: the remainder is `0`, but the machine stops (`quotient_fits`).
- A nested value outside its width.

`try_eval` never reads a binding. `const_fold` substitutes a `const` local, a never-written `var` and an integer
global with its literal **before** it calls it, so the enclosing tree folds.

## Two other evaluators

| Evaluator | Folds | Runs | Why separate |
|---|---|---|---|
| `Expression::const_int` (`axle_ast/src/expression/const_int.rs`) | enum discriminants, over the **AST** | before expressions are HIR: enum lowering and the stdlib build | both must give the same tag, and no HIR exists yet |
| `global_const_eval` (`hir_builder/pre_passes/`) | top-level `const` / `let` and class `static` initialisers, to a typed `FoldedConst` | pass 1, while ids are reserved | follows the typing of a local binding; a call is refused (E0720) |

**`const_int` against `try_eval`:**

| | `const_int` | `try_eval` |
|---|---|---|
| Tree | AST (`BinaryOp` / `UnaryOp`) | HIR (`ArithOp` / `BitOp` / `UnaryOp`) |
| Width check | only the final value, by whoever stores it | every nested operation |
| Operators | also `~`; no `>>>`; shifts bounded by the carrier | as listed above |

The single final check is sound for a discriminant: the constant **is** the tag, so nothing is re-evaluated at
run time.

Guard: the unit tests of `axle_sema_core/src/int_eval.rs` (truncating division, remainder sign, narrow `>>>`,
shift at the width, `MIN % -1`), and `axle_sema_passes/src/hir_passes/numeric/const_fold_tests.rs`.

## See also

- [`../transforms/arithmetic-folds.md`](../transforms/arithmetic-folds.md) — the `const_fold` pass that consumes `try_eval`.
- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — range propagation.
- [`../pipeline/pre-passes.md`](../pipeline/pre-passes.md) — when global constants are folded.
