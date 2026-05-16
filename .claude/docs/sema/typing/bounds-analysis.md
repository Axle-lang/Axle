# Bounds analysis — `bounds/infer` + `bounds/propagate`

`hir_builder/bounds/` — infers `[lo, hi]` ranges on integral values and propagates them through the flow.

## Goals

1. **Bounds-check elimination** (future) — if sema knows `i ∈ [0, N)`, codegen can skip the bounds check on `arr[i]` (with `arr.len() == N`).
2. **Range metadata for LLVM** — emit `!range !{i32 0, i32 N}` on loads whose values are constrained (e.g. bool loads `[0, 2)`).
3. **Static diagnostics** — `arr[10]` on a `i32[5]` literal becomes a compile-time error via `range_check.rs`.

## Pipeline

### `bounds::infer`
`HirVisit` walker assigning an initial range to each numeric `HirExpr`:
- Literals: trivial range `[v, v+1)`
- `0..N` loops: the induction var has range `[0, N)`
- Comparisons: a check `if (i < 10)` narrows `i` to `[lo, 10)` on the then branch

### `bounds::propagate`
Propagates ranges through operations:
- `a + b`: sum range = `[a.lo + b.lo, a.hi + b.hi)` (with overflow check)
- `a * b`: monotone if signs known, else `[-MAX, MAX]`
- `a % b`: `[0, b.hi)` if `a >= 0` and `b > 0`

## Status today

The analysis is **partial**:
- Ranges on bool / RTTI tags are emitted as `!range` LLVM metadata (see [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md)).
- Bounds-check elimination as a HIR transform isn't written yet (gated on dominator tree — see `transforms/` open items in [`.claude/roadmap/remaining.md`](../../../roadmap/remaining.md)).
- The `range_check` blocking check rejects out-of-range literal indices but doesn't track arbitrary ranges.

## See also

- [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md) — the blocking check
- [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md) — !range LLVM metadata
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — const-eval for static bounds
