# Arithmetic and reduction operations

**What.** The fused multiply-add `Fma` and the horizontal reductions `Sum`, `Max` and `Min`.

**Why.** Float kernels rely on the fused form, and reductions collapse a vector to one lane. `Fma` takes a runtime-kernel path on the four wired shapes and an LLVM intrinsic path elsewhere. The reductions take the runtime path only on float lanes of those shapes; integer lanes always use the intrinsic.

**How.** Sema checks the operand shape. Codegen picks the runtime kernel when the shape has one, and the intrinsic otherwise.

This page covers four operations that combine or reduce vectors: `Fma`, `Sum`, `Max`, `Min`.

## `Fma` — `a.fma(b, c) = a * b + c`

Fused multiply-add — float lanes only.

- **Arity**: 3.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: `vector_builtins/instance.rs::build_fma`, routed from `instance::route`:
  - `!shape.elem.is_float()` → **E0718** (`vector_op_requires_float`).
  - Per-arg `shape.matches_vec` → **E0716** on shape mismatch.
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).
- **Codegen**: `vector_builtins/fma.rs::lower_fma`:
  - **Runtime kernel path** (when `RuntimeKernel::for_fma(cg, shape)` answers: the shape has a kernel **and** the compiled target has no FMA — see below). Allocates 4 entry-block `alloca <L x elem>` slots (`a`, `b`, `c`, `out`), spills the three input vectors, calls `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`, reloads from `out`. The symbol is built via `axle_common::abi::symbol::simd_fma_symbol(elem_tag, lanes)`.
  - **Inline intrinsic path** (every other case: a shape with no kernel, or any shape on a target with FMA). Declares `llvm.fma.v<lanes>f<bits>` lazily via `labels::ll_fma_intrinsic` and emits a `call` with the three vector args. Where the target has FMA that is one `vfmadd` (or `fmla`) per vector; where it has not, LLVM emits one exact libm `fma` call per lane.

The four runtime-kernel shapes are exactly `f32x4`, `f32x8`,
`f64x2`, `f64x4` — codified in `vector_builtins/runtime_kernel.rs::RuntimeKernel`.
Whether the target has FMA comes from `CodegenOptions::simd`, which the driver
fills from the CPU/feature pair stamped on every function (the answer sema plans
against), so `--target-cpu native`, `x86-64-v3` or an AArch64 target inline the
intrinsic and only the default x86-64 target keeps the kernel. Both paths round
once, so the choice never changes a result.

```text
a.fma(b, c)  ──► build_fma (float lanes, else E0718)
                    │
                    ▼
     RuntimeKernel::for_fma(shape) ?
       yes ─► spill a, b, c ─► call __axle_simd_fma_<elem>x<lanes> ─► reload out
       no  ─► call llvm.fma.v<lanes>f<bits>
```

## Summary by operation

| Builtin | Operands | Runtime kernel (float lanes, `RuntimeKernel` shapes) | Inline LLVM, float lanes | Inline LLVM, integer lanes |
|---|---|---|---|---|
| `Fma` | `a, b, c : Vec<elem, lanes>` (float only, E0718) | `__axle_simd_fma_<elem>x<lanes>`, only when the target has no FMA | `llvm.fma.v<lanes>f<bits>` | not built (E0718 in sema) |
| `Sum` | `v` | `__axle_simd_reduce_fadd_<shape>` | `llvm.vector.reduce.fadd`, seeded `0.0` | `llvm.vector.reduce.add`, no seed |
| `Max` | `v` | `__axle_simd_reduce_fmax_<shape>` | `llvm.vector.reduce.fmax` | `llvm.vector.reduce.smax` / `umax` by lane signedness |
| `Min` | `v` | `__axle_simd_reduce_fmin_<shape>` | `llvm.vector.reduce.fmin` | `llvm.vector.reduce.smin` / `umin` by lane signedness |

## Reduction operations — `Sum`, `Max`, `Min`

All three horizontal-reduction operations take a single vector and produce the lane scalar.

- **Arity**: 1; each takes only the receiver vector.
- **Sema**: `vector_builtins/instance.rs::build_reduction` (receiver-only check shared across the three).
- **Result**: `elem` (= `shape.elem.to_hir_type()`).

### `Sum` — `v.sum()`

Horizontal reduce-add to the lane scalar.

- **Codegen**: `vector_builtins/reduce.rs::lower_sum`:
  - **Runtime kernel path** (float lane + `RuntimeKernel::of`). Spills `v` to alloca, scalar output alloca, calls `__axle_simd_reduce_fadd_<elem>x<lanes>(in*, out*)`, reloads. Symbol built via `simd_reduce_symbol(op_tag, elem_tag, lanes)` where `op_tag` comes from `VectorOp::reduce_op_tag()` (`Sum → "fadd"`).
  - **Inline float path**. `llvm.vector.reduce.fadd.v<lanes>f<bits>` with a `0.0` accumulator seed.
  - **Inline integer path**. `llvm.vector.reduce.add.v<lanes>i<bits>` — no accumulator (matches LLVM's integer reducer signature).

### `Max` / `Min` — `v.max()` / `v.min()`

Horizontal reduce-max / reduce-min.

- **Codegen**: `vector_builtins/reduce.rs::lower_reduce_minmax`:
  - **Runtime kernel path** (float lane + `RuntimeKernel::of`). Same `__axle_simd_reduce_<op>_…` symbol family with `op_tag` = `"fmax"` / `"fmin"`.
  - **Inline float path**. `llvm.vector.reduce.fmax/fmin.v<lanes>f<bits>`.
  - **Inline integer path**. The lane signedness picks the opcode (`shape.elem.is_signed()`): signed lanes emit `llvm.vector.reduce.smax/smin.v<lanes>i<bits>`, unsigned lanes (`u8x16`, …) emit `umax/umin`. The four intrinsic factories are `labels::ll_reduce_{smax,smin,umax,umin}_intrinsic`.

## Dispatch

All four operations follow the **instance receiver** path: `a.fma(b, c)`, `v.sum()`, `v.max()`, `v.min()` — the vector value is the receiver, routed through `dispatch_vec_instance` in sema.

## See also

- [`../cpu-dispatch.md`](../cpu-dispatch.md) — runtime kernel symbols and CPU dispatch mechanism

Samples: `tests/samples/compile_pass/simd/splat_fma_sum.axle` (`f64x4` FMA and
`sum`, which reach the runtime trampolines) and
`tests/samples/compile_pass/simd/instance_reduce.axle` (the instance-form
reductions). The float `sum` IR shape is pinned by
`crates/6-tools/axle_cli/tests/integration/fast_float_reduction.rs`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `fma` on integer lanes | not built, by design: sema refuses it with **E0718**, and the lowering reports an internal error if one reaches it | `vector_builtins/instance.rs::build_fma` (sema) |
| Runtime kernels for integer `sum` / `max` / `min`, and for shapes beyond the four wired float shapes | not built; those shapes use the inline LLVM intrinsic | a new entry in `axle_common::limits::SIMD_DISPATCH_SHAPES` and a `define_reduce_shape!` invocation in `axle_runtime::simd_dispatch::reduce` |
| A V3 kernel for `max` and `min` | not built, by design: an AVX chain collapses to the scalar loop's throughput on the wired shapes | `axle_runtime::simd_dispatch::reduce::install` |
