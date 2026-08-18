# Arithmetic and reduction operations

This page covers four operations that combine or reduce vectors: `Fma`, `Sum`, `Max`, `Min`.

## `Fma` — `a.fma(b, c) = a * b + c`

Fused multiply-add — float lanes only.

- **Arity**: 3.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance`:
  - `!shape.elem.is_float()` → **E0718** (`vector_op_requires_float`).
  - Per-arg `shape.matches_vec` → **E0716** on shape mismatch.
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).
- **Codegen**: `vector_builtins/fma.rs::lower_fma`:
  - **Runtime kernel path** (when `has_runtime_kernel(shape)` — see below). Allocates 4 entry-block `alloca <L x elem>` slots (`a`, `b`, `c`, `out`), spills the three input vectors, calls `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`, reloads from `out`. The symbol is built via `axle_common::abi::symbol::simd_fma_symbol(elem_tag, lanes)`.
  - **Inline intrinsic path** (every other shape). Declares `llvm.fma.v<lanes>f<bits>` lazily via `labels::ll_fma_intrinsic` and emits a `call` with the three vector args. LLVM legalises per the compile-time `target-features` baseline.

The four runtime-kernel shapes are exactly `f32x4`, `f32x8`,
`f64x2`, `f64x4` — codified in `vector_builtins/mod.rs::has_runtime_kernel`.

## Reduction operations — `Sum`, `Max`, `Min`

All three horizontal-reduction operations take a single vector and produce the lane scalar.

- **Arity**: 1; each takes only the receiver vector.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance` (receiver-only check shared across the three).
- **Result**: `elem` (= `shape.elem.to_hir_type()`).

### `Sum` — `v.sum()`

Horizontal reduce-add to the lane scalar.

- **Codegen**: `vector_builtins/reduce.rs::lower_sum`:
  - **Runtime kernel path** (float lane + `has_runtime_kernel`). Spills `v` to alloca, scalar output alloca, calls `__axle_simd_reduce_fadd_<elem>x<lanes>(in*, out*)`, reloads. Symbol built via `simd_reduce_symbol(op_tag, elem_tag, lanes)` where `op_tag` comes from `VectorOp::reduce_op_tag()` (`Sum → "fadd"`).
  - **Inline float path**. `llvm.vector.reduce.fadd.v<lanes>f<bits>` with a `0.0` accumulator seed.
  - **Inline integer path**. `llvm.vector.reduce.add.v<lanes>i<bits>` — no accumulator (matches LLVM's integer reducer signature).

### `Max` / `Min` — `v.max()` / `v.min()`

Horizontal reduce-max / reduce-min.

- **Codegen**: `vector_builtins/reduce.rs::lower_reduce_minmax`:
  - **Runtime kernel path** (float lane + `has_runtime_kernel`). Same `__axle_simd_reduce_<op>_…` symbol family with `op_tag` = `"fmax"` / `"fmin"`.
  - **Inline float path**. `llvm.vector.reduce.fmax/fmin.v<lanes>f<bits>`.
  - **Inline integer path**. The lane signedness picks the opcode (`shape.elem.is_signed()`): signed lanes emit `llvm.vector.reduce.smax/smin.v<lanes>i<bits>`, unsigned lanes (`u8x16`, …) emit `umax/umin`. The four intrinsic factories are `labels::ll_reduce_{smax,smin,umax,umin}_intrinsic`.

## Dispatch

All four operations follow the **instance receiver** path: `a.fma(b, c)`, `v.sum()`, `v.max()`, `v.min()` — the vector value is the receiver, routed through `dispatch_vec_instance` in sema.

## See also

- [`../cpu-dispatch.md`](../cpu-dispatch.md) — runtime kernel symbols and CPU dispatch mechanism
