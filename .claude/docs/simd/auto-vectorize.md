# Auto-vectorize — sema rewrite + `@vectorize` + loop hints

> **STATUS** : PARTIAL — the `@vectorize` / `@unroll` hint path (path 2) ships
> and is the LLVM-delegated route. The sema-side scalar-loop rewrite (path 1,
> `hir_passes::auto_vectorize`) recognises only the two loop shapes named
> below; every other loop is left for LLVM. See the status table in
> [`README.md`](README.md) and [`## Limits`](#limits).

Axle vectorises along two complementary paths:

1. **Sema rewrite (`hir_passes::auto_vectorize`).** Two loop shapes are
   rewritten **in sema** into a vectorised main loop plus a scalar tail
   for the `count % width` remainder — or the main loop alone when there
   provably is no remainder (`legality::tail_is_statically_empty`: both
   bounds literal and the trip count an exact multiple of the width). The
   residual is built with `bounds_prechecks: Vec::new()`, so an
   unreachable one is a live bounds guard plus a live `axle_panic_oob`
   block that no later pass revisits — three of them in the `nucleotides`
   benchmark before the test existed. Both forms share the one test:
   - the **element-wise store** form
     `for i of lo..hi { d[i] = <expr over s_k[i]> }` whose RHS is built
     from same-index loads, loop-invariant scalar splats, `+ - *`, integer
     negation, and `/` by a literal divisor that cannot trap (map /
     zip-map / AXPY). The destination is a buffer addressed through a
     pointer — a dynamic `T[]` or an owned / borrowed pointer; a fixed
     `T[N]` is the storage itself and stays scalar;
   - the **accumulator reduction** form
     `for i of lo..hi { acc = acc + <expr over s_k[i]> }` (`+` only,
     `auto_vectorize/reduce.rs`) — the addend is vectorised into a lane-wise
     partial-sum accumulator closed by a horizontal `sum()`. An integer
     accumulator is rewritten unconditionally; a float accumulator only
     under `FpMode::Fast` (`@float(fast)`), since splitting an FP sum into per-lane
     partials reassociates it.

   The vector body uses the existing `VectorBuiltin` load/store and the
   Vec-typed `ArithBinary` path, so codegen learns nothing new. This
   **guarantees** the SIMD form independent of LLVM's cost model. Sound
   without an alias analysis: the same-index restriction means each lane
   reads and writes only its own column, so the lanes are independent even
   when `d` aliases a source.

   The lane count is the widest register the target executes that the trip
   count actually fills (`legality::select_lanes`): 512-bit on AVX-512F,
   256 on AVX2, else the 128-bit baseline, halving down when a constant
   trip count cannot fill the widest shape. A float `a*s1[i] + s2[i]`
   contracts into a single `VectorOp::Fma` when the target has an FMA unit
   — Axle's default `FpMode::Contract` licenses exactly that fusion.
   `hir_analyses::loop_unroll` then stamps `Boost(AUTOVEC_INTERLEAVE_FACTOR)`
   on the emitted loop so several vector iterations run in flight.

   What the rewrite refuses is tabulated under [`## Limits`](#limits) below.

2. **LLVM-delegated hints.** Every other loop keeps the previous
   behaviour: sema stamps a `LoopUnrollDirective`
   (`hir_analyses::loop_unroll`) that codegen translates into
   `!llvm.loop.*` metadata, and **LLVM's** loop pipeline decides. This
   is the fallback for everything the rewrite leaves scalar.

Explicit SIMD remains available through the typed builtins
([`builtins.md`](builtins.md)).

## Preconditions for the sema rewrite

### Bounds-guard preservation — every buffer, `{dst} ∪ {sources}`

The vector `Load`/`Store` builtins are always emitted with
`BoundsCheckPolicy::Elided` — intentionally unchecked. A scalar access that
was guarded cannot simply become one: the `axle_panic_oob` it would have
raised turns into a read or a write past the buffer, with no `unsafe`
anywhere. So every buffer the loop indexes — the destination store **and
every source load** `s[i]`, the latter reported by the same walk that
rebuilds the vector value (`VecBuild::buffers`) — is asked what its scalar
access was stamped (`hir_passes/loops/auto_vectorize/bounds.rs`):

- **Nothing is owed** when that access emitted no guard: its `check` is
  `Elided` (sema proved the index) or `Waived` (`unsafe`), or its
  `len_source` is `Unknown` — a bare `ptr<T>`, which codegen addresses with
  the flat `T [i]` GEP and guards against nothing — or the buffer is a
  `malloc<T>(N)` local with constant `N` and the span is literal, starts at
  or above zero, and ends at or below `N`. The `Unknown` case is asked before
  `check`, because `check` alone reads it as owed: codegen refuses a precheck
  whose stamp names no length (`mem::index::stamped_array_len`), so building
  one aborts a program that compiles at `-O0`. `loop_bounds_hoist` refuses
  the same stamp on the same grounds.
- **Otherwise a precheck is owed.** The vector main loop — a C-style `for`,
  which carries `bounds_prechecks` like `while` and `for-of` do — gets a
  `HirBoundsPrecheck` per such buffer, against `n_vec`, the exclusive end
  of the span the lanes cover. Codegen emits it once, after the induction is
  seeded: it traps when `n_vec` exceeds the buffer's length, which is exactly
  when the scalar loop would have trapped at some index below `n_vec`. The
  trap is raised before the first lane rather than at the offending element
  — the lift `loop_bounds_hoist` makes too, and unobservable past the abort.
  The scalar tail keeps its own per-iteration guards.

A precheck bounds the span from above only. An owed guard therefore also
requires `lo` to be a non-negative literal; a runtime start keeps the loop
**scalar**. A parameter or a local of unknown length is guarded like any
other buffer — reading it as "already unchecked" is the premise that let
`sum_n(a, 100)` over a four-element `a` read ninety-six elements past it
(`arrays/loop_hoist_bound_traps.axle`).

### Degenerate runtime span (`hi < lo`) stays iso-semantic

A scalar `for i of lo..hi` with `hi < lo` runs zero times; the rewrite
preserves that for a runtime span through **signed** division in the
`n_vec` computation. `n_vec = lo + ((hi - lo [+1]) / width) * width`: when
`hi < lo`, `hi - lo` is negative, the signed `/ width` truncates toward
zero, and `n_vec ≤ lo`, so the vector main loop's `iv < n_vec` guard is
false on the first iteration (zero vector iterations) and the scalar tail
`n_vec..hi` is `low..lower` ⇒ empty. Both halves run zero times, matching
the scalar loop. A future change that recomputed the span as **unsigned**
would break this and must keep the invariant (locked by the
`vectorize_degenerate_runtime_range` sample).

## `@vectorize` user annotation

```axle
@vectorize
for (i of 0..n) {
    c[i] = a[i] + b[i];
}
```

Emits `!llvm.loop.vectorize.enable = true` at the loop latch. Forces LLVM to vectorise (unless it proves impossible — alias, dependencies, etc.).

Without annotation, LLVM decides per its cost model. The annotation is a **user hint** to force the decision when we know it's worth it.

## `@unroll(factor)`

```axle
@unroll(4)
for (i of 0..n) {
    arr[i] = compute(i);
}
```

Forces LLVM to unroll the loop by 4. Emits `!llvm.loop.unroll.count = 4`.

## Auto-hint heuristics

If the user doesn't write an annotation, sema's `hir_analyses::loop_unroll`
([`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md))
stamps a `LoopUnrollDirective` on the loop ; codegen reads the variant
at the latch and translates it to `!llvm.loop.*` metadata.

- **Affine** + small body → vectorize.enable + unroll
- **Nested** → a for-of over a small const range (`0..K`, `K` within
  `SMALL_TRIP_MAX`) whose body holds an inner loop is stamped `unroll.disable`
  on the **outer** loop; the inner loop is decided on its own shape by the same
  pass (see
  [`loops-and-calls.md`](../sema/analyses/lowering-stamps/loops-and-calls.md))
- **Random access** (scattered indexed read) in a small, call-free body →
  `unroll.count` = `RANDOM_ACCESS_UNROLL_FACTOR`; a large body or one holding a
  call keeps the back end's default (see
  [`loops-and-calls.md`](../sema/analyses/lowering-stamps/loops-and-calls.md))
- **Strided** → vectorize with adapted width
- **Small const-N** → full unroll

## SimdCapabilities

`axle_common::SimdCapabilities` carries the host capabilities (`has_sse2_or_neon` / `has_avx2` / `has_avx512f` / `has_fma`), parsed from the LLVM feature string the kernel's `machine::host_cpu()` answers with.

Sema consumes the snapshot via `AnalyzeOptions::simd_capabilities` (`Option<SimdCapabilities>`); the CLI populates it from `axle_codegen::host_simd_capabilities()`, LSP / tests leave it `None` and fall back to the permissive baseline. Sema rejects `@vectorize(width: N)` requests the host can't satisfy through `vectorize_width_unsupported` (**E0292** — `error::msg::simd`).

The snapshot also reaches `hir_passes::auto_vectorize`, through `PipelineConfig::simd_capabilities` and the transform schedule's `XformInputs` sink: `max_lane_bits()` picks the lane width, and `has_fma` licenses the FMA contraction.

See [`target-features.md`](target-features.md).

## Limits

What the **sema rewrite** refuses. Each is a gate in
`hir_passes::auto_vectorize`, and every refusal leaves the loop scalar — the
conservatism runs towards *not vectorising*, never towards dropping a guard.

| Refusal | Gate | Why |
|---|---|---|
| Body is not a single same-index element-wise store | `HirBlock::single_assign` | The soundness argument is "lane `i` touches only column `i`". A multi-statement body has no such argument, and this pass carries no alias or dependence analysis. |
| Any access is shifted or uses another index (`s[i-1]`, `s[j]`) | index-shape check | A shifted access is a loop-carried dependence; lanes stop being independent. |
| A load whose buffer is not one place (`c.next()[i]`, `t[k][i]`) | `emit::build_vec` via `HirExpr::names_one_buffer` | The vector loop evaluates the receiver once per `lanes` elements where the scalar loop evaluated it per element: a call would run fewer times, and an indexed buffer could change under the loop. Only a binding, `self` or a global reached through fields, tuple elements and casts is read once. |
| The induction `i` appears as a *value*, not only as an index | index-shape check | A lane's value of `i` differs from the scalar loop's, so any use as data changes the result. |
| Constant trip count below `AUTOVEC_MIN_TRIP_COUNT` (8) or below the lane count | `is_profitable_trip` | A vector loop plus a tail costs more than the scalar loop it replaces. A **runtime** trip count is always considered profitable — the tail absorbs a small remainder. |
| No lane count ≥ 2 fills the trip count, down to `SIMD_BASELINE_LANE_BITS` (128) | `select_lanes` | Halving from the host's widest register stops at the baseline. Taking the widest unconditionally would *lose* loops: 12 iterations fill eight `i32` lanes but not sixteen, so an AVX-512 host would refuse what a baseline host vectorises. |
| A loop bound that could carry a side effect (a call, an index) | `is_pure_bound` | The bound is duplicated across the main-loop condition and the tail's lower bound. Only a local read, a parameter, or an integer literal may be duplicated. A read of a top-level `const` global reaches this gate already resolved to the literal it names — `hir_passes::const_fold` substitutes every integer global read on the codegen path, from the value sema stamped on the `HirGlobal`. |
| A reduction whose operator is not `+` (`max`, `min`, `*`, `-`) | `reduce` | The pass recognises one accumulator shape, `acc = acc + <elementwise>`, and splits it into per-lane partials plus a horizontal add. Every other operator needs its own identity seed and its own horizontal-reduce lowering. |
| Float negation inside a vectorised addend | `emit::build_vec` | Integer `-x` becomes `0 - x`, exact under wraparound. Float negation is *not* `0.0 - x` — they differ at `x = +0.0`, which IEEE distinguishes from `-0.0` — and the HIR carries no vector unary op, so the loop stays scalar. |

Two further boundaries are worth naming because they are not refusals:

- **The residual is not free.** The scalar tail is emitted with
  `bounds_prechecks: Vec::new()`, so every access in the cloned body keeps its
  own runtime guard and its own `axle_panic_oob` block, and no later pass
  revisits it. `tail_is_statically_empty` exists to skip emitting a residual
  that provably runs zero times — three such loops in the `nucleotides`
  benchmark, none of which can execute.
- **`is_pure_bound` rests on `HirBlock::single_assign`.** A `Local` bound is safe to
  duplicate only because the body reassigns no local. Widening
  `single_assign` to admit multi-statement bodies invalidates that
  assumption and must revisit this gate.
- **The clone is re-stamped.** The rewrite duplicates the bound and the body
  into the main loop and the tail, so the finished statement is re-numbered once
  at its single installation point (`refresh_stmt_ids`). A duplicate `HirNodeId`
  would let each id-keyed table on `HirProgram` answer one node's question with
  another's stamped fact, with no diagnostic anywhere.

Outside the rewrite, path 2 (`@vectorize` / `@unroll`) stamps `!llvm.loop.*`
metadata and delegates: whether LLVM's loop vectoriser then fires is outside
Axle's record. A `@vectorize(width: N)` the host cannot satisfy is rejected at
sema with **E0292** rather than silently downgraded.

## See also

- [`vec-types.md`](vec-types.md) — manual vec types
- [`builtins.md`](builtins.md) — manual SIMD
- [`cpu-dispatch.md`](cpu-dispatch.md) — how the host's widest register is discovered at startup
- [`target-features.md`](target-features.md) — the `SimdCapabilities` snapshot this pass reads
- [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md) — `loop_unroll` directive stamp
