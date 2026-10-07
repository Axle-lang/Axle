# SIMD — vector types + builtins + CPU dispatch + auto-vectorize

Axle exposes a fully-typed SIMD surface (`f32x8.splat(0.0)`,
`a.fma(b, c)`, `v.sum()`, `v[k]`, `v.withLane(k, x)`, `f32x8(1.0, …)`,
vector arithmetic `a + b`) lowered through one HIR variant
([`HirCallTarget::VectorBuiltin`]) to inline LLVM vector IR or, for
the four wired float shapes, to multi-versioned runtime kernels
selected at process startup from `cpuid` plus the `XCR0` state the OS
saves (`cpu_features::detect`). For ordinary scalar loops,
Axle vectorises along two complementary paths: (1) a **sema-side
rewrite** (`hir_passes::auto_vectorize`) that turns an affine same-index
element-wise `for i of lo..hi { d[i] = <expr over s_k[i]> }` into a
vector main loop (`SIMD_BASELINE_LANE_BITS`-wide) plus a scalar tail,
emitted through the existing `VectorBuiltin` / Vec-typed `ArithBinary`
path; and (2) `@vectorize` / `@unroll` loop hints stamped as
`!llvm.loop.*` metadata (the `loop_unroll` pass), delegating the rest to
LLVM's loop pipeline. See [`auto-vectorize.md`](auto-vectorize.md).

This folder documents the entire SIMD subsystem end-to-end (lexer →
sema → HIR → codegen → runtime). The matching user-facing pages live
under `docs/src/vectorisation/simd.md` + `docs/src/vectorisation/simd-cpu-dispatch.md`.

## Status

| Capability | Pipeline reach | Status |
|---|---|---|
| Type-level `Vec<elem, lanes>` (`HirType::Vec`) — ten lane elem kinds: eight integer (`i8`/`i16`/`i32`/`i64` × signed/unsigned) + two float (`f32`/`f64`) | `parse_simd_vec_name` → `HirType::Vec` → LLVM `<lanes x elem>` via `HirTypeMapper` | ✅ |
| Method dispatch — value form `v.method(args)` (`dispatch_vec_instance`), index form `v[k]`, static form `Tx<L>.method(args)` → `HirCallTarget::VectorBuiltin { shape, op }` | sema `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/` → codegen `hir_codegen/vector_builtins/` | ✅ |
| Surface ops | `splat`, `load`, `store`, `storeCompressed`, `fma`, `sum`, `max`, `min`, `select`, `shuffle` (one or two sources, any result width), `eq`, `lt`, `gt`, `movemask` (up to 64 lanes), `lane` (`v[k]`), `withLane` + the bare `f32x8(…)` literal constructor | ✅ |
| Lane conversions | `T.convert(v)` / `T.saturate(v)` / `T.reinterpret(v)` — widen, narrow, saturating pack, same-bits view — [`builtins/convert.md`](builtins/convert.md) | ✅ |
| Lane-wise integer arithmetic | `laneMin`, `laneMax`, `abs`, `addSaturating`, `subSaturating`, `mulHigh`, `dotPairs`, `leadingZeros`, `popcount` — target-free patterns x86 selects as one instruction each — [`builtins/lanewise.md`](builtins/lanewise.md) | ✅ |
| Lane-wise ordered comparisons | `a.lt(b)` / `a.gt(b)` → integer mask (`-1` / `0`); `icmp {s,u}lt` / `{s,u}gt` by lane signedness, ordered `fcmp olt` / `ogt` on float lanes (NaN → `0`) — `vector_builtins/cmp.rs::lower_compare`, shared with `eq` | ✅ |
| Vector arithmetic | `+` / `-` / `*` / `/` / `%` on matching `(elem, lanes)` shapes (no broadcasting, no cross-shape arith) — lowers through `ops::arith_vector`, which reads the lane's stamped `ScalarSignedness` and reaches the same kernel opcode doors the scalar path does; `/` and `%` carry the lane-wise divisor guard | ✅ |
| Vector bitwise and shifts | `&` / `\|` / `^` / `~` / `<<` / `>>` / `>>>` on integer-lane shapes, same shape rule as arithmetic; a shift count may be a scalar of the lane type, broadcast into a `Splat` by sema — lowers through `ops::bit_vector`, `>>` reading the stamped `ScalarSignedness` (`ashr` / `lshr`); compound `&=` … `>>=` share both | ✅ |
| Cross-platform CPU dispatch | `__axle_simd_init` probes the host at startup, installs the best variant per shape into `AtomicPtr<()>` slots; every call from generated IR is one `Acquire` load + indirect call | ✅ |
| Wired runtime kernels | FMA + `sum` / `max` / `min` for `f32x4`, `f32x8`, `f64x2`, `f64x4` (V3 = AVX2+FMA path) | ✅ |
| Loop hint stamping (LLVM-delegated auto-vec) | `@vectorize` / `@unroll` annotations + `hir_analyses::loop_unroll` heuristic detectors → `!llvm.loop.*` metadata; LLVM performs the vectorisation | ✅ |
| Sema-side scalar-loop → SIMD rewrite | `hir_passes::auto_vectorize` rewrites affine same-index element-wise loops → vector main loop + scalar tail | 🟡 PARTIAL |

> **STATUS** : the typed SIMD surface (types, builtins, arithmetic, CPU
> dispatch, `@vectorize`/`@unroll` hints) is **shipped**. The **sema-side
> auto-vectoriser** (`hir_passes::auto_vectorize`) is **PARTIAL**: it
> rewrites affine same-index element-wise loops (map / zip-map / AXPY
> over `+ - *`, integer negation, and a non-trapping literal-divisor
> `/`) **and** additive accumulator reductions (`acc = acc + <expr over
> s[i]>` — integer unconditionally, float under `FpMode::Fast`). It does
> **not** yet cover non-additive `min`/`max` reductions, shifted-index
> stencils, widening maps, or float negation — those loops fall back to
> the LLVM-delegated hint path. See [`auto-vectorize.md`](auto-vectorize.md)
> §"Limits" and
> [`../../roadmap/README.md`](../../roadmap/README.md).

## Navigation

| Page | Topic |
|---|---|
| [`vec-types.md`](vec-types.md) | `HirType::Vec` shape, the ten lane elem kinds (signed/unsigned ints + floats), the `parse_simd_vec_name` grammar (lane bit-widths × total bit-width), `VectorElem` / `VectorShape` helpers in `axle_hir::expr::vector_op` |
| [`builtins.md`](builtins.md) | Every `VectorOp` variant — arity, sema validators, codegen lowering, LLVM intrinsics, error codes |
| [`vector-arith.md`](vector-arith.md) | `+ - * / %` and `& \| ^ ~ << >> >>>` on `Vec<elem, lanes>` — shape rule, the scalar shift count's `Splat`, sema check + codegen path |
| [`cpu-dispatch.md`](cpu-dispatch.md) | `axle_runtime::simd_dispatch` — `cpuid` probe, `CpuLevel` (Baseline / V2 / V3 / V4), per-shape `AtomicPtr<()>` install/load, trampoline ABI, `uses_simd` gate |
| [`auto-vectorize.md`](auto-vectorize.md) | `@vectorize` / `@unroll` annotations + `hir_analyses::loop_unroll` heuristics |
| [`target-features.md`](target-features.md) | `axle_common::SimdCapabilities` snapshot + `axle_codegen::host_simd_capabilities` + `AnalyzeOptions::simd_capabilities` |

## Cross-crate map (single source of truth per concern)

| Concern | Authoritative location |
|---|---|
| Lane elem + shape types | `axle_hir::expr::vector_shape::{VectorElem, VectorShape}`, `axle_hir::expr::vector_op::VectorOp` |
| HIR call-target variant | `axle_hir::HirCallTarget::VectorBuiltin { shape, op }` |
| Type-name parser (`f32x8` → `HirType::Vec`) | `axle_sema::hir_builder::types::parse_simd_vec_name` |
| Sema method dispatch | `axle_sema::hir_builder::expr::dispatch::calls::vector_builtins::*` |
| Vector arith check | `axle_sema::hir_builder::expr::binary::arith::check` |
| Vector bitwise / shift check (stand-alone and compound) | `axle_sema::hir_builder::expr::binary::bit_vector::check_operands` |
| Sema diagnostic factories (E0714-E0718, E0292 `@vectorize` width) | `axle_sema::error::msg::simd` |
| Codegen lowering | `axle_codegen::hir_codegen::vector_builtins::*` |
| LLVM intrinsic name factories | `axle_codegen::labels::ll_fma_intrinsic` + `ll_reduce_{fadd,fmax,fmin,smax,smin,iadd}_intrinsic` |
| LLVM SSA label constants | `axle_codegen::labels::LL_VEC_*` |
| Runtime trampoline symbols | `axle_common::abi::symbol::{SIMD_INIT, simd_fma_symbol, simd_reduce_symbol}` |
| Runtime kernels + dispatch table | `axle_runtime::simd_dispatch::{mod, cpu_features, fma, reduce}` |
| `uses_simd` init gate | `axle_hir::HirProgram::uses_simd` (sema flips it in `make_vec_call`); codegen reads it in `functions::emit_body` |
| Codegen prologue emission | `axle_codegen::hir_codegen::functions::main_prologue::emit_simd_init` |

## Targeted gain

On critical kernels: **4 to 7×** vs scalar code.

## See also

- [`../codegen/optimization/overview.md`](../codegen/optimization/overview.md) — LLVM metadata attached during emission (TBAA, `!range`, `!nonnull`, `!align`, …)
- [`../sema/analyses/lowering-stamps/loops-and-calls.md`](../sema/analyses/lowering-stamps/loops-and-calls.md) — `loop_unroll` directive feeding auto-vectorize
- [`../errors/codes/simd.md`](../errors/codes/simd.md) — SIMD vector method dispatch (E0714-E0718) and the `@vectorize` width gate

[`HirCallTarget::VectorBuiltin`]: ../../../crates/0-base/axle_hir/src/expr/call_target.rs
