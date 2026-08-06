# Bounds analysis — `bounds/infer` + `bounds/propagate`

`hir_builder/bounds/` — infers `[lo, hi]` ranges on integral values and propagates them through the flow.

## Goals

1. **Bounds-guard policy** — `check_index_access` returns a `BoundsCheckPolicy` (`axle_hir::expr::signedness`) for every `arr[i]`: `Elided` when `0 ≤ idx < N` is provable against the live range scope, else `Checked`. It is stamped on `HirIndexExpr.check` / `HirLValue::Index.check` at lowering (the only point the `BoundsScope` ranges are live). Codegen reads the field: for a `Checked` index into a statically-sized inline array (`i32[N]`, type `Array{Static(N)}`) it emits `icmp uge idx, N → axle_panic_oob(idx, N)` before the GEP; an `Elided` index emits the bare GEP. Heap buffers and dynamic `T[]` are not guarded (see Status).
2. **Range metadata for LLVM** — emit `!range !{i32 0, i32 N}` on loads whose values are constrained (e.g. bool loads `[0, 2)`).
3. **Static diagnostics** — `arr[10]` on a `i32[5]` literal becomes a compile-time error in `check_index_access` itself (the same call that returns the policy). The hard error (E0293 out-of-bounds / E0294 negative) is independent of the `Checked`/`Elided` policy.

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

## What holds

- Ranges on bool / RTTI tags are emitted as `!range` LLVM metadata (see [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md)).
- Statically-sized inline arrays (`i32[N]`, type `Array{Static(N)}`) are bounds-safe: an unprovable index emits the runtime guard against the compile-time `N`, a provable one elides it. A first `Elided` proof is decided at lowering from the live `BoundsScope`; a chain of post-lowering analyses then upgrades further still-`Checked` accesses — `hir_analyses::range` (forward interval analysis with loop widening), `hir_analyses::bounds_dom` (dominance, below), `hir_analyses::bounds_redundancy` (an earlier dominating access on the same base whose guard already covers a narrower offset, decided over the kernel dominator tree), `hir_analyses::relational` (cross-variable, below), and `hir_analyses::loop_bounds_hoist` (one preheader precheck replacing a per-iteration guard). Each only ever flips `Checked → Elided`, so an un-run pass keeps every guard.
- **Dominance elision** (`hir_analyses::bounds_dom`, runs after `range`): two identical `Checked` accesses to the same static-length receiver and the same index re-emit the same `icmp uge idx, N → trap` (`arr[i] = arr[i] + arr[i-1]`, `a[i] op= a[i]`). The pass walks each statement's expression tree in codegen-evaluation order (for an `Assign`/`Compound` the target place — and its guard — is walked before the value) and stamps a later access `Elided` when an identical one strictly dominates it on the same unconditional path with no reassignment between. Conditional nodes (`&&`/`||`/`??`/ternary/`match`/call/block) are barriers that reset the dominator set; a binding write, a `Field`/`Deref` store, or `&x` clears it; an `arr[i]` element store does not (base pointer, index, and length unchanged). Only compile-time-length receivers participate, so the guard length is identical at both sites.
- Heap buffers (`malloc<T>(N)`, type `HeapOwned<T>`) and dynamic arrays (`T[]`) carry a `[ capacity | length ]` header at allocation (see [`../../memory/tiers/dynamic-arrays.md`](../../memory/tiers/dynamic-arrays.md)). `check_index_access` still returns no compile-time in-bounds proof for them (it inspects only the receiver type, which is not `Array{Static}` here), so their `Checked` policy stands, and **codegen acts on it**: a dynamic `T[]` index loads the `length` from the header at `ptr - 8` and guards against it; a const-count buffer guards against the compile-time `N`. A still-`Checked` heap/dynamic access is then reasoned about *between variables* by `hir_analyses::relational` (below), which upgrades it to `Elided` when a difference-relation chain proves it in bounds.
- **Relational elision** (`hir_analyses::relational`, runs after `range` / `bounds_dom` — full design in [`../analyses/relational.md`](../analyses/relational.md)): a forward *must*-dataflow over the kernel difference-bound domain ([`axle_sema_kernel::relational`]) composes cross-variable guards a per-value interval cannot — `i < n` and `n ≤ a.length` compose to `i < a.length` on a runtime-length `a`. It also runs a two-stage **class-invariant** engine for the SwissTable hot loop (`self.keys[h & self.mask]`): *inference* reads the field-to-field relations a container's constructor proves (`keys.length == cap`, `mask == cap - 1`); *assume-guarantee verification* keeps only those every rebinding method (`__rehashInto`) re-establishes; the verified set is then seeded into each method, so a masked index `slot = X & self.mask` bounds into `[0, mask] ⊂ [0, keys.length)` — **but only where the state proves `mask ≥ 0`**. On the *read* path a probe guard `while (probed < self.cap)` supplies `cap ≥ 1` locally; on the *write* path (`put` / `__insertRaw` / `HashSet.add`, which probe under `while (true)`) `cap ≥ 1` is recovered as a class invariant by the interprocedural **positivity** tier (`relational::positivity`): the sole rebind `__rehashInto(newCap)` is provably called only with `newCap = cap · 2 ≥ 1`, discharged at *every* call site — complete because E0519 `__`-method privacy makes those call sites the class's own methods. Like the others it only ever flips `Checked → Elided`.
- Constant AND-mask indices: `bounds::infer` proves `x & C` lies in `[0, C]` for any `x` when `C` is a non-negative constant (masking clears the high bits), so `arr[i & (N-1)]` against an `N`-slot array elides regardless of `i`. The variable-mask analogue (`x & self.mask` against a runtime buffer) is the relational class-invariant path above.
- `check_index_access` rejects provably out-of-range / negative literal indices (E0293 / E0294) at lowering but doesn't track arbitrary ranges. The `range_check` blocking check is a separate concern — it gates non-`Range<T>` for-of iterables (E0517), not index bounds.

## See also

- [`../checks/range-and-double-await.md`](../checks/range-and-double-await.md) — the `range_check` blocking check (E0517 iterables)
- [`../../codegen/optimization/metadata.md`](../../codegen/optimization/metadata.md) — !range LLVM metadata
- [`../lowering/int-eval.md`](../lowering/int-eval.md) — const-eval for static bounds
