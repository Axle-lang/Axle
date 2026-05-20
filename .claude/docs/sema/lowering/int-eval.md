# Compile-time integer evaluator

`hir_builder/int_eval/` (split into `mod.rs` + `limits.rs`) — evaluates constant integer expressions at compile time.

## Used for

1. **`T[N]`** — `N` must be a constant i32. Non-constant → `E0001` "array size must be a compile-time constant".
2. **`const NAME = expr;`** — `expr` must be evaluable.
3. **`range_check` bounds** — to check if a literal index is in-range.
4. **`bounds::infer`** — to propagate `[lo, hi]` ranges.

## Evaluable

- Integer literals (int / hex / bin / oct, with/without suffix)
- Pure arithmetic: `+`, `-`, `*`, `/`, `%`, `<<`, `>>`, `&`, `|`, `^`, `~`
- Comparisons (result in `0` / `1`)
- `??` on constant Nullable
- References to already-evaluated `const NAME`

## Not evaluable

- Function calls (except builtin `min`/`max`/`abs`)
- Field access
- `new T(...)`
- Anything via a mutable variable

## Overflow

Exact check in `i64`. On overflow → `E0019`. For narrower types (`i32`, etc.) the result is validated to fit in the target range.

## See also

- [`../typing/bounds-analysis.md`](../typing/bounds-analysis.md) — range propagation
- [`../transforms/arithmetic-folds.md`](../transforms/arithmetic-folds.md) — const_fold runtime on HirExpr (different)
