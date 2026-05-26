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

If the user doesn't write an annotation, sema's `analysis::loop_unroll`
([`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md))
stamps a `LoopUnrollDirective` on the loop ; codegen reads the variant
at the latch and translates it to `!llvm.loop.*` metadata.

- **Affine** + small body → vectorize.enable + unroll
- **Nested** → outer unroll.disable + inner vectorize
- **Random access** → unroll.disable
- **Strided** → vectorize with adapted width
- **Small const-N** → full unroll

## SimdCapabilities

`axle_common::SimdCapabilities` carries the host capabilities (AVX2 / AVX512 / SSE4.2 / NEON / etc.). Detected at runtime via CPUID (x86) or `getauxval(AT_HWCAP)` (ARM/Linux).

Sema can consume `SimdCapabilities` via `AnalyzeOptions::with_simd_capabilities(caps)` to gate transforms requiring a certain capability level (e.g. f32x16 requires AVX-512).

See [`target-features.md`](target-features.md).

## See also

- [`vec-types.md`](vec-types.md) — manual vec types
- [`builtins.md`](builtins.md) — manual SIMD
- [`../sema/analyses/lowering-stamps.md`](../sema/analyses/lowering-stamps.md) — `loop_unroll` directive stamp
