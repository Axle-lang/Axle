# Auto-vectorize — sema rewrite + `@vectorize` + loop hints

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
     zip-map / AXPY);
   - the **accumulator reduction** form
     `for i of lo..hi { acc = acc + <expr over s_k[i]> }` (`+` only,
     `auto_vectorize/reduce.rs`) — the addend is vectorised into a lane-wise
     partial-sum accumulator closed by a horizontal `sum()`. An integer
     accumulator is rewritten unconditionally; a float accumulator only
     under `FpMode::Fast` (`@fast`), since splitting an FP sum into per-lane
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

   See [`../../roadmap/remaining.md`](../../roadmap/remaining.md) for what
   is *not* yet covered (float negation, non-additive `min`/`max`
   reductions, shifted-index stencils, widening maps).

2. **LLVM-delegated hints.** Every other loop keeps the previous
   behaviour: sema stamps a `LoopUnrollDirective`
   (`hir_analyses::loop_unroll`) that codegen translates into
   `!llvm.loop.*` metadata, and **LLVM's** loop pipeline decides. This
   is the fallback for everything the rewrite leaves scalar.

Explicit SIMD remains available through the typed builtins
([`builtins.md`](builtins.md)).

## Preconditions for the sema rewrite

### Bounds-guard preservation — the proof spans `{dst} ∪ {sources}`

The vector `Load`/`Store` builtins are always emitted with
`BoundsCheckPolicy::Elided` — intentionally unchecked. The rewrite is
therefore legal only where the corresponding scalar access would *also*
have been elided, i.e. `hi ≤ static_buf_count(buf)` is provable at compile
time. This must hold for the destination store **and every source load**
`s[i]`, not the destination alone: `index_bounds_proven_safe`
(`hir_passes/auto_vectorize/mod.rs`) is applied across
`{dst} ∪ {sources}`, where the source `Index` receivers are gathered by
`collect_index_receivers`. If *any* buffer has a `static_buf_count` (a
`malloc<T>(N)` local with constant `N`) and `hi` is not a literal proven
≤ `N`, the scalar access would guard at runtime via `axle_panic_oob`;
vectorising it would silently replace that trap with a heap over-read /
overflow. So an unproven source keeps the loop **scalar**, preserving the
scalar `axle_panic_oob` trap. A buffer with no `static_buf_count` (e.g. a
parameter of unknown length) is treated as already-unchecked and does not
block the rewrite.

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
- **Nested** → outer unroll.disable + inner vectorize
- **Random access** → unroll.disable
- **Strided** → vectorize with adapted width
- **Small const-N** → full unroll

## SimdCapabilities

`axle_common::SimdCapabilities` carries the host capabilities (`has_sse2_or_neon` / `has_avx2` / `has_avx512f` / `has_fma`), parsed from the LLVM feature string produced by `TargetMachine::get_host_cpu_features()`.

Sema consumes the snapshot via `AnalyzeOptions::simd_capabilities` (`Option<SimdCapabilities>`); the CLI populates it from `axle_codegen::host_simd_capabilities()`, LSP / tests leave it `None` and fall back to the permissive baseline. Sema rejects `@vectorize(width: N)` requests the host can't satisfy through `vectorize_width_unsupported` (**E0292** — `error::msg::simd`).

The snapshot also reaches `hir_passes::auto_vectorize`, through `PipelineConfig::simd_capabilities` and the transform schedule's `XformInputs` sink: `max_lane_bits()` picks the lane width, and `has_fma` licenses the FMA contraction.

See [`target-features.md`](target-features.md).

## See also

- [`vec-types.md`](vec-types.md) — manual vec types
- [`builtins.md`](builtins.md) — manual SIMD
- [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md) — `loop_unroll` directive stamp
