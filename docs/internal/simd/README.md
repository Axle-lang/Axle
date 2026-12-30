# SIMD — vector types + builtins + CPU dispatch + auto-vectorize

**What.** Axle's SIMD subsystem: a typed vector surface (`Vec<elem, lanes>`), the builtins that act on it, a runtime that picks a CPU-specific kernel, and two ways scalar loops become vector code.

**Why.** A scalar loop uses one lane of the CPU's vector unit. Typed vectors let the programmer state the lane shape, and the rewrite and the hints let the compiler do the same for affine loops.

**How to read it.** Start from the question below, then follow the main path diagram.

## Start from the question

| You want to know | Page |
|---|---|
| Which vector types exist and how `f32x8` is parsed | [`vec-types.md`](vec-types.md) |
| What a vector method lowers to | [`builtins.md`](builtins.md) |
| What `a + b` or `a >> n` on vectors does | [`vector-arith.md`](vector-arith.md) |
| Why a scalar loop was (not) vectorised | [`auto-vectorize.md`](auto-vectorize.md) |
| Which CPU features the compiler plans for | [`target-features.md`](target-features.md) |
| How the runtime picks an `fma` kernel | [`cpu-dispatch.md`](cpu-dispatch.md) |

## How a vector op reaches the machine

**Most vector ops lower to inline LLVM vector IR.** The surface (`f32x8::splat(0.0)`, `a.fma(b, c)`, `v.sum()`, `v[k]`, `v.withLane(k, x)`, `f32x8(1.0, …)`, `a + b`) goes through one HIR variant, [`HirCallTarget::VectorBuiltin`].

| Case | Where it runs |
|---|---|
| `fma` on `f32x4`, `f32x8`, `f64x2`, `f64x4`, target without FMA | multi-versioned runtime kernel, chosen at process start from `cpuid` plus the `XCR0` state (`cpu_features::detect_host`) |
| `sum` / `max` / `min` on float lanes | inline halving tree, the order the language defines |
| Scalar `sin` / `cos` widened by LLVM's loop vectoriser, x86_64, relaxed floats | vector math kernels of `axle_runtime::simd_dispatch::vmath`, folded into the module by `compiler/vector_kernels.rs` |
| Everything else | inline LLVM vector IR |

A scalar loop becomes vector code by two complementary paths:

1. **Sema-side rewrite** (`hir_passes::loops::auto_vectorize`).
   - It describes a counted `for i of lo..hi` to the vectorisation engine ([`../overview/kernels/vectorize.md`](../overview/kernels/vectorize.md)).
   - On the engine's plan it rebuilds the loop as a vector main loop plus a remainder, on the existing `VectorBuiltin` / Vec-typed `ArithBinary` path.
   - The lane count is the widest one the trip count fills, never narrower than the 128-bit `SIMD_BASELINE_LANE_BITS`.
2. **`@vectorize` / `@unroll` hints**, stamped as `!llvm.loop.*` metadata by the `loop_unroll` pass. LLVM's loop pipeline does the rest.

See [`auto-vectorize.md`](auto-vectorize.md). The user-facing pages are `docs/public/vectorisation/simd.md` and `docs/public/vectorisation/simd-cpu-dispatch.md`.

The main path, from a scalar loop or a surface call to the machine code that runs:

```text
for i of lo..hi { d[i] = a[i] * s + b[i]; }      scalar source loop
        │  sema: hir_passes::loops::auto_vectorize (path 1)
        ▼
vector main loop (Load, ArithBinary on Vec, Store) + scalar tail
        │  HirCallTarget::VectorBuiltin { shape, op }
        ▼  codegen: axle_codegen_lowering::vector_builtins::lower
        ├─ Fma on a RuntimeKernel shape, target without FMA
        │     call __axle_simd_fma_<shape> ──► trampoline: Acquire load of the slot,
        │                                      indirect call to the kernel installed at startup
        ├─ Sum / Max / Min on float lanes ──► the halving tree, inline (fold_lanes)
        └─ every other op or shape ──► inline LLVM vector IR (llvm.fma, llvm.vector.reduce.*, …)
```

FMA takes the runtime path only when the compiled target has no FMA unit; with one,
`llvm.fma` is a single instruction and the trampoline would only add cost.

## Status

| Capability | Pipeline reach | Status |
|---|---|---|
| Type-level `Vec<elem, lanes>` (`HirType::Vec`) — ten lane elem kinds: eight integer (`i8`/`i16`/`i32`/`i64` × signed/unsigned) + two float (`f32`/`f64`) | `parse_simd_vec_name` → `HirType::Vec` → LLVM `<lanes x elem>` via `HirTypeMapper` | Shipped |
| Method dispatch — value form `v.method(args)` (`dispatch_vec_instance`), index form `v[k]`, static form `Tx<L>::method(args)` → `HirCallTarget::VectorBuiltin { shape, op }` | sema `hir_builder/expr/dispatch/calls/intrinsics/vector_builtins/` → codegen `axle_codegen_lowering/src/vector_builtins/` | Shipped |
| Surface ops | `splat`, `load`, `store`, `storeCompressed`, `fma`, `sum`, `max`, `min`, `select`, `shuffle` (one or two sources; the result is any nameable width), `eq`, `lt`, `gt`, `movemask` (up to 64 lanes), `lane` (`v[k]`), `withLane` + the bare `f32x8(…)` literal constructor | Shipped |
| Lane conversions | `T::convert(v)` / `T::saturate(v)` / `T::reinterpret(v)` — widen, narrow, saturating pack, same-bits view — [`builtins/convert.md`](builtins/convert.md) | Shipped |
| Lane-wise float ops | `sqrt`, `floor`, `ceil`, `trunc`, `round`, and the float half of `abs` / `laneMin` / `laneMax` — [`builtins.md`](builtins.md) | Shipped |
| Indirect and strided loads | `Gather`, `GatherAddresses`, `LoadInterleaved`: built by sema passes, no surface spelling | Shipped |
| Lane-wise arithmetic | `laneMin`, `laneMax`, `abs`, `addSaturating`, `subSaturating`, `mulHigh`, `dotPairs`, `leadingZeros`, `popcount` — target-free patterns; `laneMin`, `laneMax` and `abs` also take float lanes — [`builtins/lanewise.md`](builtins/lanewise.md) | Shipped |
| Lane-wise ordered comparisons | `a.lt(b)` / `a.gt(b)` → integer mask (`-1` / `0`); `icmp {s,u}lt` / `{s,u}gt` by lane signedness, ordered `fcmp olt` / `ogt` on float lanes (NaN → `0`) — `vector_builtins/cmp.rs::lower_compare`, shared with `eq` | Shipped |
| Vector arithmetic | `+` / `-` / `*` / `/` / `%` on matching `(elem, lanes)` shapes (no broadcasting, no cross-shape arith) — lowers through `ops::arith_vector`, which reads the lane's stamped `ScalarSignedness` and reaches the same kernel opcode doors the scalar path does; `/` and `%` carry the lane-wise divisor guard | Shipped |
| Vector bitwise and shifts | `&` / `\|` / `^` / `~` / `<<` / `>>` / `>>>` on integer-lane shapes, same shape rule as arithmetic; a shift count may be a scalar of the lane type, broadcast into a `Splat` by sema — lowers through `ops::bit_vector`, `>>` reading the stamped `ScalarSignedness` (`ashr` / `lshr`); compound `&=` … `>>=` share both | Shipped |
| Cross-platform CPU dispatch | `__axle_simd_init` probes the host at startup, installs the best variant per shape into `AtomicPtr<()>` slots; every call from generated IR is one `Acquire` load + indirect call | Shipped |
| Wired runtime kernels | FMA for `f32x4`, `f32x8`, `f64x2`, `f64x4`, taken only on a target without FMA (otherwise it is the inline `llvm.fma`) | Shipped |
| Horizontal float reductions | `sum` / `max` / `min` as the fixed halving tree, inline on every shape: the same bits on every CPU, `log2(lanes)` steps, the scalar `max` / `min` rule at each pair — [`builtins/arithmetic-and-reduction.md`](builtins/arithmetic-and-reduction.md) | Shipped |
| Loop hint stamping (LLVM-delegated auto-vec) | `@vectorize` / `@unroll` annotations + `hir_analyses::loops::loop_unroll` heuristic detectors → `!llvm.loop.*` metadata; LLVM performs the vectorisation | Shipped |
| Sema-side scalar-loop → SIMD rewrite | `hir_passes::loops::auto_vectorize` (entry door, the `axle_sema_kernel::vectorize` engine, exit door) rewrites counted loops of same-index and constant-offset element-wise bodies, `let` temporaries, conditional values and reductions → vector loops + a remainder | Partial |

> **STATUS** : the typed SIMD surface (types, builtins, arithmetic, CPU
> dispatch, `@vectorize`/`@unroll` hints) is **shipped**.
>
> The **sema-side auto-vectoriser** (`hir_passes::loops::auto_vectorize`) is **PARTIAL**. It rewrites:
>
> - element-wise stores over `+ - * & | ^ ~`, negation, shifts by a count every lane shares, a non-trapping `/` and integer conversions;
> - `let` temporaries;
> - conditional values as lane selects: `c ? a : b`, `if … else` stores, a `match` over an integer key;
> - a record read at a constant stride (`s[3 * i + k]`, every member read, the buffer proven apart from every stored one);
> - reductions (`+ * & | ^ min max`, interleaved across independent accumulators; integer unconditionally, float only under `FpMode::Fast`).
>
> A reduction-free store whose destination is provably distinct from every source ends in one overlapping vector instead of a scalar tail. A `while` that steps a counter by one is read as the range the counter walks.
>
> It does **not** cover shifts by a count that differs per lane, interleaved stores, or shifted-index stencils over buffers that may alias. Those loops fall back to the LLVM-delegated hint path. See [`auto-vectorize.md`](auto-vectorize.md), its Limits section.

## Pages

| Page | Topic |
|---|---|
| [`vec-types.md`](vec-types.md) | `HirType::Vec` shape, the ten lane elem kinds (signed/unsigned ints + floats), the `parse_simd_vec_name` grammar (lane bit-widths × total bit-width), the `VectorElem` and `VectorShape` helpers, held in `axle_hir_core` |
| [`builtins.md`](builtins.md) | Every `VectorOp` variant — arity, sema validators, codegen lowering, LLVM intrinsics, error codes |
| [`vector-arith.md`](vector-arith.md) | `+ - * / %` and `& \| ^ ~ << >> >>>` on `Vec<elem, lanes>` — shape rule, the scalar shift count's `Splat`, sema check + codegen path |
| [`cpu-dispatch.md`](cpu-dispatch.md) | `axle_runtime::simd_dispatch` — `cpuid` probe, `CpuLevel` (Baseline / V2 / V3 / V4), per-shape `AtomicPtr<()>` install/load, trampoline ABI, `uses_simd` gate |
| [`auto-vectorize.md`](auto-vectorize.md) | the sema rewrite (two doors around the engine, what is recognised, remainder and accumulator choices, the refusals) + `@vectorize` / `@unroll` annotations + `hir_analyses::loops::loop_unroll` heuristics |
| [`target-features.md`](target-features.md) | `axle_common::SimdCapabilities` snapshot + `axle_codegen::host_simd_capabilities` + `AnalyzeOptions::simd_capabilities` |

## Cross-crate map (single source of truth per concern)

| Concern | Authoritative location |
|---|---|
| Lane elem + shape types | `axle_hir_core::vector::{VectorElem, VectorShape}`, `axle_hir_core::vector::VectorOp` |
| HIR call-target variant | `axle_hir::expr::HirCallTarget::VectorBuiltin { shape, op }` |
| Type-name parser (`f32x8` → `HirType::Vec`) | `axle_sema_lowering::hir_builder::types::parse_simd_vec_name` |
| Sema method dispatch | `axle_sema_lowering::hir_builder::expr::dispatch::calls::intrinsics::vector_builtins::*` |
| Vector arith check | `axle_sema_lowering::hir_builder::expr::binary::arith::check` |
| Vector bitwise / shift check (stand-alone and compound) | `axle_sema_lowering::hir_builder::expr::binary::bit_vector::check_operands` |
| Sema diagnostic factories (E0714-E0718, E0292 `@vectorize` width) | `axle_sema_core::error::msg::simd` |
| Codegen lowering | `axle_codegen_lowering::vector_builtins::*` |
| LLVM intrinsic name factories | `axle_codegen_lowering::labels::ll_fma_intrinsic` + `ll_reduce_{iadd,smax,smin,umax,umin}_intrinsic` |
| LLVM SSA label constants | `axle_codegen_lowering::labels::LL_VEC_*` |
| Runtime trampoline symbols | `axle_common::abi::symbol::{SIMD_INIT, simd_fma_symbol}` |
| Runtime kernels + dispatch table | `axle_runtime::simd_dispatch::{mod, cpu_features, fma, fused_f32, level_cap, vmath}` |
| Float reduction tree | `axle_codegen_llvm_kernel::horizontal::LaneFold`, `FnBuilder::fold_lanes` |
| `uses_simd` init gate | `HirProgram::uses_simd`, raised by sema (`set_uses_simd`), read by codegen |
| Codegen prologue emission | `axle_codegen_lowering::functions::main_prologue::emit_simd_init` |

## Targeted gain

The gain is largest where a kernel is dominated by lane-wise work that the wired shapes cover. The size of the gain depends on the machine and the benchmark, so this page does not state a figure.

## See also

- [`../codegen/optimization/overview.md`](../codegen/optimization/overview.md) — LLVM metadata attached during emission (TBAA, `!range`, `!nonnull`, `!align`, …)
- [`../sema/analyses/lowering-stamps/loops-and-calls.md`](../sema/analyses/lowering-stamps/loops-and-calls.md) — `loop_unroll` directive feeding auto-vectorize
- [`../errors/codes/simd.md`](../errors/codes/simd.md) — SIMD vector method dispatch (E0714-E0718) and the `@vectorize` width gate

[`HirCallTarget::VectorBuiltin`]: /crates/0-base/axle_hir/src/expr/calls/call_target.rs

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Sema-side auto-vectorisation of a shift by a per-lane count, interleaved stores, `match` over an enum and stencils over buffers that may alias | not covered; those loops fall back to the LLVM-delegated hint path | the entry door in `hir_passes::loops::auto_vectorize::enter` (see the Limits section of auto-vectorize.md) |
| Runtime multi-version kernels for an op other than FMA, or for shapes beyond `f32x4`, `f32x8`, `f64x2`, `f64x4` | not wired | the `axle_runtime::simd_dispatch` kernel table and its install step |
