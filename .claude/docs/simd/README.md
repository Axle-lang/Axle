# SIMD — vector types + auto-vectorize

> **STATUS** : ✅ shipped through Phase 3b. Surface API (`f32x8.splat/load/store/fma/sum/max/min/select/shuffle`, literal-list constructor `f32x8(...)`, vector arith `a + b`) is live end-to-end (parse → sema → HIR → codegen → LLVM IR). Vector comparison (`a > b → mask`) is the remaining Phase-3 follow-up.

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
| 3a | HirType::Vec + parse_simd_vec_name + LLVM lowering | ✅ |
| 3b | Surface syntax `f32x8.method(args)` (sema dispatch + `HirCallTarget::VectorBuiltin { shape, op }`) | ✅ |
| 3c | Vector cmp (`a > b → mask`) end-to-end | ❌ |
| 3d | Cross-platform CPU dispatch (FMA + reductions multi-versioned via `axle_runtime::simd_dispatch`, gated on `HirProgram::uses_simd`) | ✅ |
| 4 | Loop auto-vectorize + purity / termination analyses | ✅ |

## Targeted gain

On critical kernels: **4 to 7×** vs scalar code.

## See also

- [`../codegen/optimization/overview.md`](../codegen/optimization/overview.md) — LLVM metadata attached during emission (TBAA, `!range`, `!nonnull`, `!align`, …)
- [`vec-types.md`](vec-types.md), [`builtins.md`](builtins.md), [`auto-vectorize.md`](auto-vectorize.md), [`target-features.md`](target-features.md) — per-area detail
