# SIMD — vector types + auto-vectorize

> **STATUS** : PARTIAL.
> - **Phase 0/1/2/4** ✅ shipped (see `git log` — tag `v0.1.x`).
> - **Phase 3a** ⚠️ partial: `HirType::Vec` + LLVM lowering + name parsing + `simd::build_vec_fma` helper are in place; the **surface syntax** (`f32x8.fma(a,b,c)`, etc.) **isn't wired yet**.

## What for

Let critical kernels (dot product, matmul, convolution, FFT) express manual vectorisation when LLVM auto-vectorize doesn't kick in.

For 99% of code, auto-vectorize ([`auto-vectorize.md`](auto-vectorize.md)) suffices — manual SIMD is the escape hatch.

## Navigation

- [`vec-types.md`](vec-types.md) — `f32x4`, `f32x8`, `i32x4`, `i32x8`, etc.
- [`builtins.md`](builtins.md) — `splat` / `load` / `store` / `fma` / `sum` / `max` / `min` / `select` / `shuffle`
- [`auto-vectorize.md`](auto-vectorize.md) — `@vectorize` annotation + loop hints + heuristics
- [`target-features.md`](target-features.md) — `SimdCapabilities` + `host_simd_capabilities`

## Status by phase

| Phase | Scope | Status |
|---|---|---|
| 0 | Optimization tree setup, centralised kind IDs | ✅ |
| 1 | param_attrs, fast_math, runtime_attrs, tail_call, branch_weights | ✅ |
| 2 | tbaa, range_md, invariant_md, nonnull_md, align_md, lifetime | ✅ |
| 3a | HirType::Vec + parse_simd_vec_name + LLVM lowering + simd::build_vec_fma | ✅ |
| 3b | Surface syntax `f32x8.method(args)` (sema dispatch + BuiltinId variants) | ❌ |
| 4 | Loop auto-vectorize + purity / termination analyses | ✅ |

## Targeted gain

On critical kernels: **4 to 7×** vs scalar code.

## See also

- [`../codegen/optimization/overview.md`](../codegen/optimization/overview.md) — LLVM metadata attached during emission (TBAA, `!range`, `!nonnull`, `!align`, …)
- [`vec-types.md`](vec-types.md), [`builtins.md`](builtins.md), [`auto-vectorize.md`](auto-vectorize.md), [`target-features.md`](target-features.md) — per-area detail
