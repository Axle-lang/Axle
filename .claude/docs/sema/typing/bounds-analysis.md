# Bounds analysis — `bounds/infer` + `bounds/propagate`

`hir_builder/bounds/` — infers `[lo, hi]` ranges on integral values and propagates them through the flow.

## Goals

1. **Bounds-guard policy** — `check_index_access` returns a `BoundsCheckPolicy` (`axle_hir::expr::signedness`) for every `arr[i]`: `Elided` when `0 ≤ idx < N` is provable against the live range scope, else `Checked`. It is stamped on `HirIndexExpr.check` / `HirLValue::Index.check` at lowering (the only point the `BoundsScope` ranges are live). Codegen reads the field: for a `Checked` index whose receiver has a compile-time-known length (a static `i32[N]` inline array or a heap buffer with a const `static_buf_count`) it emits `icmp uge idx, N → axle_panic_oob(idx, N)` before the GEP; an `Elided` index emits the bare GEP.
2. **Range metadata for LLVM** — emit `!range !{i32 0, i32 N}` on loads whose values are constrained (e.g. bool loads `[0, 2)`).
3. **Static diagnostics** — `arr[10]` on a `i32[5]` literal becomes a compile-time error via `range_check.rs`. The hard error (E0293 / E0294) is independent of the `Checked`/`Elided` policy.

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

- Ranges on bool / RTTI tags are emitted as `!range` LLVM metadata (see [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md)).
- Statically-sized inline arrays (`i32[N]`, type `Array{Static(N)}`) are bounds-safe: an unprovable index emits the runtime guard against the compile-time `N`, a provable one elides it. The elision is decided at lowering from the live `BoundsScope`, not a separate post-lowering pass — no published range map is needed.
- Heap buffers (`malloc<T>(N)`, type `HeapOwned<T>`) and dynamic arrays (`T[]`, a bare pointer) carry no in-bounds proof from `check_index_access` (it inspects only the receiver type, which is not `Array{Static}` here), so their `Checked` policy is a forward-compatible marker only — codegen leaves the access unguarded. Guarding them against a runtime length header is planned, not yet implemented.
- The `range_check` blocking check rejects out-of-range literal indices but doesn't track arbitrary ranges.

## See also

- [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md) — the blocking check
- [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md) — !range LLVM metadata
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — const-eval for static bounds
