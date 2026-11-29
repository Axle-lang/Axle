# Auto-vectorize — sema rewrite + `@vectorize` + loop hints

**What.** How a scalar loop becomes a vector loop: a rewrite in sema for two affine loop shapes, and loop hints that hand the rest to LLVM.

**Why.** LLVM's cost model does not always vectorise a loop the program can prove safe. The rewrite makes the vector form certain for the shapes it covers, and the hints let the programmer force the decision elsewhere.

**How.** Sema recognises the loop shape and rebuilds it as a vector main loop plus a scalar tail. Any other loop gets a `!llvm.loop` hint, and LLVM decides.

> **STATUS** : PARTIAL — the `@vectorize` / `@unroll` hint path (path 2) ships
> and is the LLVM-delegated route. The sema-side scalar-loop rewrite (path 1,
> `hir_passes::loops::auto_vectorize`) recognises only the two loop shapes named
> below; every other loop is left for LLVM. See the status table in
> [`README.md`](README.md) and [`## Limits`](#limits).

Axle vectorises along two complementary paths:

1. **Sema rewrite (`hir_passes::loops::auto_vectorize`).** Two loop shapes are
   rewritten **in sema** into a vectorised main loop plus a scalar tail
   for the `count % width` remainder — or the main loop alone when there
   provably is no remainder (`LaneSpan::tail_is_statically_empty` in `legality.rs`: both
   bounds literal and the trip count an exact multiple of the width). The
   residual is built with `bounds_prechecks: Vec::new()`, so an
   unreachable one would keep a live bounds guard and a live `axle_panic_oob`
   block that no later pass revisits. `LaneSpan::tail_is_statically_empty` keeps such a
   residual out of the output. Both forms share the one test:
   - the **element-wise store** form
     `for i of lo..hi { d[i] = <expr over s_k[i]> }` whose RHS is built
     from same-index loads, loop-invariant scalar splats, `+ - *`, integer
     negation, and a `/` that cannot trap (a float one, or an integer one by a
     safe literal divisor or a divisor stamped proven `>= 1`; map /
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
   `hir_analyses::loops::loop_unroll` then stamps `Boost(AUTOVEC_INTERLEAVE_FACTOR)`
   on the emitted loop so several vector iterations run in flight.

   What the rewrite refuses is tabulated under [`## Limits`](#limits) below.

2. **LLVM-delegated hints.** Every other loop keeps the previous
   behaviour: sema stamps a `LoopUnrollDirective`
   (`hir_analyses::loops::loop_unroll`) that codegen translates into
   `!llvm.loop.*` metadata, and **LLVM's** loop pipeline decides. This
   is the fallback for everything the rewrite leaves scalar.

```text
scalar                                 vector rewrite (W = lanes of the chosen register)
for i of lo..hi {                      let n_vec = lo + ((hi - lo) / W) * W;
    d[i] = a[i] * s + b[i];            for i of lo..n_vec {          // vector main loop
}                                          d.store(i, a.load(i) * splat(s) + b.load(i));
                                       }
                                       for i of n_vec..hi {          // scalar tail, guards kept
                                           d[i] = a[i] * s + b[i];
                                       }
```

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
  `new T[N]` local with constant `N` and the span is literal, starts at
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
(`tests/samples/compile_pass/arrays/loop_hoist_bound_traps.axle`).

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

Without a source annotation, sema's `hir_analyses::loops::loop_unroll`
([`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md))
stamps one `LoopUnrollDirective` on each loop. Each loop shape runs a short
ladder of questions and stops at the first yes; codegen reads the stamped
directive at the latch and turns it into `!llvm.loop.*` metadata.

`for-of` loops (`decide_for_with_induction`):

1. a source `@vectorize` / `@unroll` hint;
2. a small constant outer range (`0..K`, `K` within `SMALL_TRIP_MAX`) around a
   heavy inner loop: `unroll.disable` on the **outer** loop. The inner loop is
   decided on its own shape by the same pass (see
   [`loops-and-calls.md`](../sema/analyses/lowering-stamps/loops-and-calls.md));
3. a trip count too short to vectorise: `NoVectorize`;
4. a scattered indexed read in a cheap, call-free body: `unroll.count` =
   `RANDOM_ACCESS_UNROLL_FACTOR`;
5. default.

`while`, `do-while` and `for` loops, which have no induction local
(`decide_no_induction`):

1. a source hint;
2. a trip count too short to vectorise: `NoVectorize` (a literal-bounded or
   doubling trip count, proven before the interval analyses run; a counting
   `while` whose limit the intervals bound under the same floor is refined to
   `NoVectorize` afterwards by `hir_analyses::loops::short_trip`, only over a
   directive still left to the back end);
3. the vector main loop `auto_vectorize` emitted: the interleave boost
   `AUTOVEC_INTERLEAVE_FACTOR`, so several vector iterations run in flight;
4. a strided scatter (`arr[i] = c; i = i + s;` with a non-constant stride,
   `loops/loop_unroll/strided.rs`): an unroll stamp, because LLVM's cost model
   misjudges that shape on x86-64;
5. default.

## SimdCapabilities

`axle_common::SimdCapabilities` carries the lane-relevant capabilities (`has_sse2_or_neon` / `has_avx2` / `has_avx512f` / `has_fma`) of the code being emitted. It is parsed from the LLVM feature string of the CPU and feature pair the build stamps on its functions.

Sema consumes the snapshot via `AnalyzeOptions::simd_capabilities` (`Option<SimdCapabilities>`). The CLI takes it from the compiler it emits with, so `--target`, `--target-cpu` and `--target-features` decide the lane widths. LSP and tests leave it `None` and fall back to the permissive baseline. Sema rejects `@vectorize(width: N)` requests the emitted target cannot satisfy through `vectorize_width_unsupported` (**E0292**, `error::msg::simd`).

The snapshot also reaches `hir_passes::loops::auto_vectorize`, through `PipelineConfig::simd_capabilities` and the transform schedule's `XformInputs` sink: `max_lane_bits()` picks the lane width, and `has_fma` licenses the FMA contraction.
See [`target-features.md`](target-features.md).

## Limits

What the **sema rewrite** refuses. Each is a gate in
`hir_passes::loops::auto_vectorize`, and every refusal leaves the loop scalar — the
conservatism runs towards *not vectorising*, never towards dropping a guard.

| Refusal | Gate | Why |
|---|---|---|
| Body is not a single same-index element-wise store | `HirBlock::single_assign` | The soundness argument is "lane `i` touches only column `i`". A multi-statement body has no such argument, and this pass carries no alias or dependence analysis. |
| Any access is shifted or uses another index (`s[i-1]`, `s[j]`) | index-shape check | A shifted access is a loop-carried dependence; lanes stop being independent. |
| A load whose buffer is not one place (`c.next()[i]`, `t[k][i]`) | `emit::build_vec` via `HirExpr::names_one_buffer` | The vector loop evaluates the receiver once per `lanes` elements where the scalar loop evaluated it per element: a call would run fewer times, and an indexed buffer could change under the loop. Only a binding, `self` or a global reached through fields, tuple elements and casts is read once. |
| The induction `i` appears as a *value*, not only as an index | index-shape check | A lane's value of `i` differs from the scalar loop's, so any use as data changes the result. |
| Trip count — or a ceiling on it — below `AUTOVEC_MIN_TRIP_COUNT` (8) or below the lane count | `LaneSpan::is_profitable` | A vector loop plus a tail costs more than the scalar loop it replaces. The ceiling comes from a loop bound that is a read of a bounded slot the function never writes (`BoundedSlots`, built once per function and carried by the `Vectorizer`): a loop that runs at most `n < lanes` times cannot fill one vector. A **runtime** trip count with no known bound is always considered profitable — the tail absorbs a small remainder. |
| No lane count ≥ 2 fills the trip count, down to `SIMD_BASELINE_LANE_BITS` (128) | `select_lanes` | Halving from the host's widest register stops at the baseline. Taking the widest unconditionally would *lose* loops: 12 iterations fill eight `i32` lanes but not sixteen, so an AVX-512 host would refuse what a baseline host vectorises. |
| A loop bound that could carry a side effect (a call, an index) | `is_pure_bound` | The bound is duplicated across the main-loop condition and the tail's lower bound. Only a local read, a parameter, or an integer literal may be duplicated. A read of a top-level `const` global reaches this gate already resolved to the literal it names — `hir_passes::const_fold` substitutes every integer global read on the codegen path, from the value sema stamped on the `HirGlobal`. |
| A reduction whose accumulator is also one of its bounds | `analyze_reduction` (`LaneSpan::reads_binding`) | The fold stores the vector partial sum into the accumulator *before* the residual is built, and the residual re-reads both bounds to size itself and to continue from the partial sum. A bound naming the accumulator would then read the folded value as its own limit, so the residual would not cover the span the scalar loop covered. The scalar loop lowers its bounds once, before the first iteration, so the only faithful rewrite would read the accumulator's initial value for the residual too; the loop stays scalar instead. |
| A reduction whose operator is not `+` (`max`, `min`, `*`, `-`) | `reduce` | The pass recognises one accumulator shape, `acc = acc + <elementwise>`, and splits it into per-lane partials plus a horizontal add. Every other operator needs its own identity seed and its own horizontal-reduce lowering. |
| Float negation inside a vectorised addend | `emit::build_vec` | Integer `-x` becomes `0 - x`, exact under wraparound. Float negation is *not* `0.0 - x` — they differ at `x = +0.0`, which IEEE distinguishes from `-0.0` — and the HIR carries no vector unary op, so the loop stays scalar. |

Two further boundaries are worth naming because they are not refusals:

- **The residual is not free.** The scalar tail is emitted with
  `bounds_prechecks: Vec::new()`, so every access in the cloned body keeps its
  own runtime guard and its own `axle_panic_oob` block, and no later pass
  revisits it. `tail_is_statically_empty` exists to skip emitting a residual
  that provably runs zero times.
- **`is_pure_bound` rests on the body writing no local.** The store form's body
  is a single `d[i] = …` and reassigns nothing; the reduction form's body writes
  its accumulator, which is why a reduction whose accumulator is one of the
  bounds is refused rather than duplicated. Widening `single_assign` to admit
  multi-statement bodies invalidates the store-form assumption and must revisit
  this gate.
- **The clone is re-stamped.** The rewrite duplicates the bound and the body
  into the main loop and the tail, so the finished statement is re-numbered once
  at its single installation point (`refresh_stmt_ids`). A duplicate `HirNodeId`
  would let each id-keyed table on `HirProgram` answer one node's question with
  another's stamped fact, with no diagnostic anywhere.

Outside the rewrite, path 2 (`@vectorize` / `@unroll`) stamps `!llvm.loop.*`
metadata and delegates: whether LLVM's loop vectoriser then fires is outside
Axle's record. A `@vectorize(width: N)` the emitted target cannot satisfy is rejected at
sema with **E0292** rather than silently downgraded.

Samples and IR guards that hold these shapes:
`tests/samples/compile_pass/simd/autovec_axpy_vs_manual_simd_agree.axle`
(the rewritten AXPY against the hand-written SIMD form),
`tests/samples/compile_pass/simd/vectorize_degenerate_runtime_range.axle`
(the `hi < lo` span) and
`tests/samples/compile_pass/arrays/loop_hoist_bound_traps.axle` (the bounds
precheck). The IR guards `crates/6-tools/axle_cli/tests/integration/autovec_bounds_precheck_ir.rs`
and `crates/6-tools/axle_cli/tests/integration/fast_float_reduction.rs` pin the
emitted shape.

## See also

- [`vec-types.md`](vec-types.md) — manual vec types
- [`builtins.md`](builtins.md) — manual SIMD
- [`cpu-dispatch.md`](cpu-dispatch.md) — how the host's widest register is discovered at startup
- [`target-features.md`](target-features.md) — the `SimdCapabilities` snapshot this pass reads
- [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md) — `loop_unroll` directive stamp

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Vectorising a `min` or `max` reduction, or any reduction whose operator is not `+` | not built; the reduction gate refuses it | the reduction matcher in `hir_passes/loops/auto_vectorize/reduce.rs`, with an identity seed and a horizontal-reduce lowering for each operator |
| Shifted-index stencils (`s[i-1]`) | not built; a shifted access is a loop-carried dependence | a dependence analysis over the index shape, before the same-index gate in `walk.rs` |
| Widening maps (a lane type changing inside the loop) | not built | the element-wise matcher in `legality.rs`, with a convert stage in `emit.rs` |
| Float negation inside a vectorised addend | not built; the HIR carries no vector unary op | a vector unary negation in the HIR, then the `emit::build_vec` arm |
