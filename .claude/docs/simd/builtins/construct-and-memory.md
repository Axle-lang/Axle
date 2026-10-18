# Construct and memory operations

**What.** The operations that build a vector from scalars or move it to and from memory: `Splat`, `LiteralConstruct`, `Load`, `Store`, `StoreCompressed`.

**Why.** A load or store on a lane group must state its alignment and its alias class exactly, or the optimiser reorders accesses that touch the same bytes.

**How.** Each operation computes one element address, then emits one vector load, store or broadcast with its alignment and metadata set.

This page covers the five operations that construct vectors or move them to/from memory: `Splat`, `LiteralConstruct`, `Load`, `Store`, `StoreCompressed`.

## `Splat` — `Tx<L>.splat(v)`

Broadcast a single scalar to every lane.

- **Arity**: 1.
- **Args**: `(v : elem)` — sema checks via `type_matches_scalar`; mismatch fires **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_splat`.
- **Codegen**: `vector_builtins/splat.rs::lower_splat`:
  1. `insertelement undef, v, i32 0` → 1-lane scratch;
  2. `shufflevector scratch, undef, <lanes x i32> zeroinitializer` → broadcast.
  - LLVM lowers the shuffle to the host's broadcast instruction
    (`vbroadcastss` on AVX, `dup` on NEON, `pshufd` on SSE2, …).

## `LiteralConstruct` — `Tx<L>(v0, v1, …, v{L-1})`

Bare type-name constructor; not a method.

- **Arity**: exactly `lanes`. Mismatch fires **E0717** (`vector_literal_lane_mismatch`).
- **Args**: each `v_i : elem` — per-arg `type_matches_scalar`; per-mismatch **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_literal_construct` (reached from `try_vector_construct`).
- **Codegen**: `vector_builtins/splat.rs::lower_literal_construct` — chained `insertelement undef, v_i, i32 i` over each lane.

## `Load` — `Tx<L>.load(buf, i)`

Typed `<L x elem>` load at `&buf[i]`, aligned to the **element**.

```text
buf : elem[]   [ e0 ][ e1 ][ e2 ][ e3 ][ e4 ][ e5 ][ e6 ][ e7 ] ...
                      ^ i
Tx<L>.load(buf, i)  reads e_i .. e_(i+L-1) as one <L x elem>
```

The index is free, so the lanes can start at any element. The alignment
claimed is the element's, not the vector's.

- **Arity**: 2.
- **Args**: `(buf : elem[] | elem[N], i : integer)`. `check_array_buf_arg` peels indexable types and checks the element type (E0716 on mismatch); `check_integer_index_arg` accepts any integer width (codegen widens to `i64` via `compute_index_gep`).
- **Sema**: `vector_builtins/memory.rs::build_load`.
- **Codegen**: `vector_builtins/memory.rs::lower_load`:
  1. `compute_index_gep` (the same helper scalar `buf[i]` uses) — handles static and dynamic arrays uniformly;
  2. `load <L x elem>, ptr %gep`;
  3. `inst.set_alignment(elem_alignment(elem))` — sema pins `buf` to `elem[]` / `elem[N]` for the lane's own element type, and `i` is a free element index, so the address is `base + i·sizeof(elem)` and its guaranteed alignment is `gcd(align(base), sizeof(elem))` = the element alignment (every backing tier aligns the base to at least the element). Claiming the *vector*'s alignment would be unsound for an arbitrary `i`; claiming `1` is sound but false — it asserts the address may be odd, which a strict-align target has to legalise against. The number is `aggregates::array::layout::elem_alignment`: the element's **ABI alignment**, read off its LLVM type. It is the same one the array allocator stamped on the allocation, so the access can never claim more than the buffer promised.
An `i8x16` load over the SwissTable's `i8[]` control bytes therefore still reads
`align 1`, by the formula rather than a carve-out.
  4. `TbaaTree::attach_lane_access` — the element's `!tbaa`, the tag a scalar `buf[i]` states, when the call's `CallEffect::buffer_bytes` (stamped by `access_bytes`, as an index into `buf` would be) lets the bytes state a type; a buffer reached through a raw pointer takes none. A byte lane goes through the byte-buffer word door, the access being `align 1` and wider than a byte ([metadata](../../codegen/optimization/metadata.md)).

## `Store` — `v.store(buf, i)`

Typed `<L x elem>` store at `&buf[i]`, aligned to the **element**. Result is `Unit`.

- **Arity**: 3.
- **Args**: `(buf : elem[] | elem[N], i : integer, v : Vec<elem, lanes>)`. Same buf/idx checks as `Load`; `v` validated via `shape.matches_vec`.
- **Sema**: `vector_builtins/memory.rs::build_store` (args assembled as `[buf, idx, v]`). `VectorOp::has_side_effect() == true` — codegen will NOT treat the call as side-effect-free.
- **Codegen**: `vector_builtins/memory.rs::lower_store`:
  1. `compute_index_gep`;
  2. `store <L x elem> %v, ptr %gep`;
  3. `inst.set_alignment(elem_alignment(elem))` — see `Load`;
  4. the element's `!tbaa` — see `Load`;
  5. Returns `i8 0` (the canonical `Unit` value) so value-flow stays uniform with scalar statements.

## `StoreCompressed` — `v.storeCompressed(buf, i, mask)`

The lanes of `v` whose `mask` lane is non-zero, written one after another from
`&buf[i]` in lane order; nothing else is written. The packing step of a sparse
output — the non-zero coefficients of a block, the matches of a scan.

- **Arity**: 3.
- **Args**: `(buf : elem[] | elem[N], i : integer, mask)`, `buf` and `i` as
  for `Store`; `mask` is `v`'s integer-mask shape (`shape.integer_mask()`, the
  shape `v.eq(w)` answers) — **E0716** otherwise.
- **Result**: `Unit`. How many lanes landed is `mask.movemask()`'s popcount,
  which the caller computes when it needs it.
- **Sema**: `vector_builtins/memory.rs::build_store_compressed` (args
  assembled as `[buf, idx, mask, v]`). `VectorOp::has_side_effect() == true`.
- **Codegen**: `vector_builtins/memory.rs::lower_store_compressed` —
  `compute_index_gep` (unchecked, on `Store`'s contract), `icmp ne mask, 0`,
  then `llvm.masked.compressstore.v<L><t>`. AVX-512 VBMI2 selects
  `vpcompressw` / `vpcompressb`, AVX-512F `vpcompressd` / `vpcompressq`; a
  target without one gets LLVM's scalarised expansion.

## Dispatch and receiver conventions

Producers route by the form a program writes them in, and a store by its receiver:
- `Splat` and `Load` take the **vector type name** as the receiver.
- `LiteralConstruct` is a bare constructor, not a method.
- `Store` and `StoreCompressed` are instance methods (`v.store(…)`, `v.storeCompressed(…)`).

The type-name spelling of an instance op is rejected with **E0714** (`vector_op_needs_instance_receiver`).

## See also

- [`../vec-types.md`](../vec-types.md) — supported `(elem, lanes)` shapes
- [`../cpu-dispatch.md`](../cpu-dispatch.md) — the runtime kernels cover `Fma` and the float reductions only; `Load`, `Store` and `StoreCompressed` are inline LLVM IR on every shape

Samples: `tests/samples/compile_pass/simd/load_store_reduce.axle` (load and
store end to end), `tests/samples/compile_pass/simd/movemask_and_compress.axle`
(`storeCompressed`), `tests/samples/compile_fail/simd/store_compressed_mask_shape.axle`
(the mask shape check) and `tests/samples/compile_fail/simd/vector_literal_lane_mismatch.axle`
(E0717). The alignment of a lane access is pinned by the IR guard
`crates/6-tools/axle_cli/tests/integration/vector_access_align_ir.rs`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A hand-written vector `load` / `store` carries no bounds guard | by design: the builtin is `BoundsCheckPolicy::Elided`, and the caller owns the index | none planned; the auto-vectorizer's precheck (`hir_passes/loops/auto_vectorize/bounds.rs`) is the one place that restates the guard |
| `storeCompressed` on targets without an AVX-512 compress store | lowered by LLVM as a scalarised expansion, not a dedicated instruction | a target-specific lowering in `hir_codegen/vector_builtins/memory.rs` if a measured case needs it |
