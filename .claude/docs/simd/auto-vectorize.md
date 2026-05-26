# Auto-vectorize — `@vectorize` + loop hints + heuristics

For 99% of code, LLVM auto-vectorize (driven by sema + codegen hints) suffices. No need for manual SIMD ([`builtins.md`](builtins.md)).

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

Sema consumes the snapshot via `AnalyzeOptions::simd_capabilities` (`Option<SimdCapabilities>`); the CLI populates it from `axle_codegen::host_simd_capabilities()`, LSP / tests leave it `None` and fall back to the permissive baseline. Sema rejects `@vectorize(width: N)` requests the host can't satisfy through `vectorize_width_unsupported` (catalogued under **E0001** — generic shape mismatch family).

See [`target-features.md`](target-features.md).

## See also

- [`vec-types.md`](vec-types.md) — manual vec types
- [`builtins.md`](builtins.md) — manual SIMD
- [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md) — `loop_unroll` directive stamp
