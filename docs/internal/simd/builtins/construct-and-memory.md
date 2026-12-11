# Construct and memory operations

**What.** The five operations that build a vector from scalars or move it to and from memory: `Splat`, `LiteralConstruct`, `Load`, `Store`, `StoreCompressed`.

**Why.** A load or store on a lane group must state its alignment and its alias class exactly, or the optimiser reorders accesses that touch the same bytes.

**How.** Each operation computes one element address, then emits one vector load, store or broadcast with its alignment and metadata set.

| Op | Surface | Receiver | Arguments | Result | Lowers to |
|---|---|---|---|---|---|
| `Splat` | `Tx<L>.splat(v)` | type name | `v : elem` | `Tx<L>` | `insertelement` + zero-mask `shufflevector` |
| `LiteralConstruct` | `Tx<L>(v0, …)` | none (bare constructor) | exactly `L` of `elem` | `Tx<L>` | `insertelement` chain |
| `Load` | `Tx<L>.load(buf, i)` | type name | `buf : elem[] \| elem[N]`, `i : integer` | `Tx<L>` | `load <L x elem>` |
| `Store` | `v.store(buf, i)` | instance | `buf`, `i` as `Load` | `Unit` | `store <L x elem>` |
| `StoreCompressed` | `v.storeCompressed(buf, i, mask)` | instance | `buf`, `i`, `mask` | `Unit` | `llvm.masked.compressstore` |

Every argument mismatch is **E0716**; a wrong argument count is **E0715**
(`vector_method_arity`), except `LiteralConstruct`'s **E0717**.

## `Splat` — `Tx<L>.splat(v)`

Broadcast one scalar to every lane.

- **Args**: `v : elem`, checked by `type_matches_scalar` — exact, signedness
  included. A bare integer literal adopts the lane type when it fits
  (`adopt_lane_literal`); one that does not fit is reported against the lane
  type, not truncated.
- **Sema**: `vector_builtins/splat.rs::build_splat`.
- **Codegen**: `vector_builtins/splat.rs::lower_splat`:
  1. `insertelement undef, v, i32 0` into a scratch vector;
  2. `shufflevector scratch, undef, zeroinitializer` — the broadcast.
- LLVM selects the host's broadcast instruction from the shuffle
  (`vbroadcastss` on AVX, `dup` on NEON, `pshufd` on SSE2, …).

## `LiteralConstruct` — `Tx<L>(v0, v1, …, v{L-1})`

A bare type-name constructor, not a method.

- **Arity**: exactly `L`; any other count is **E0717**
  (`vector_literal_lane_mismatch`).
- **Args**: each `v_i : elem`, with the same literal adoption as `Splat`; each
  mismatch is **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_literal_construct`, reached from
  `try_vector_construct`.
- **Codegen**: `vector_builtins/splat.rs::lower_literal_construct` — chained
  `insertelement undef, v_i, i32 i`, one per lane. Over literal operands the
  chain folds to a constant vector, which is how `shuffle` gets its mask.

## `Load` — `Tx<L>.load(buf, i)`

A typed `<L x elem>` load at `&buf[i]`, aligned to the **element**.

```text
buf : elem[]   [ e0 ][ e1 ][ e2 ][ e3 ][ e4 ][ e5 ][ e6 ][ e7 ] ...
                      ^ i
Tx<L>.load(buf, i)  reads e_i .. e_(i+L-1) as one <L x elem>
```

The index is free, so the lanes can start at any element, and the alignment
claimed is the element's, not the vector's.

- **Args**: `(buf : elem[] | elem[N], i : integer)`. `check_array_buf_arg`
  peels the indexable type and checks the element type; `check_integer_index_arg`
  accepts any integer width (the address computation widens it to `i64`).
- **Sema**: `vector_builtins/memory.rs::build_load`.
- **Codegen**: `vector_builtins/memory.rs::lower_load`:
  1. `compute_index_gep`, the helper scalar `buf[i]` uses, so static and
     dynamic arrays take one path. The access is `IndexAccess::unguarded`,
     its length the `CallEffect::buffer_len` that `len_source` stamped on the
     call (see Limits);
  2. `load <L x elem>, ptr %gep`;
  3. `settle_lane_access`: the element alignment, then the alias tag.

### Alignment

The address is `base + i·sizeof(elem)`, so its guaranteed alignment is
`gcd(align(base), sizeof(elem))`, which is the element's alignment (every
backing tier aligns the base to at least the element). Claiming the *vector's*
alignment would be unsound for an arbitrary `i`; claiming `1` is sound but
false — it says the address may be odd, which a strict-align target must
legalise against.

The number is `aggregates::array::layout::elem_alignment`: the element's **ABI
alignment**, read off its LLVM storage type and clamped to what every
allocating tier guarantees (an over-aligned element such as an `f64x4` would
otherwise claim more than its `malloc`-backed buffer promised). Because the
allocator stamps the same figure, an access never claims more than the buffer.
It is written through `Instruction::set_alignment`, which takes a
`ProvenAlignment`: a site may lower the claim, never raise it past what the
address proves.

An `i8x16` load over the SwissTable's `i8[]` control bytes therefore reads
`align 1`, by the formula rather than a carve-out.

### Alias class

`TbaaTree::attach_lane_access` stamps the element's `!tbaa` — the tag a scalar
`buf[i]` states — but only when the call's `CallEffect::buffer_bytes`
(stamped by `hir_analyses::access_bytes`, as for an index into `buf`) lets the
bytes state a type; a buffer reached through a raw pointer takes none. A byte
lane goes through the byte-buffer word door, the access being `align 1` and
wider than a byte. See [metadata](../../codegen/optimization/metadata.md).

## `Store` — `v.store(buf, i)`

A typed `<L x elem>` store at `&buf[i]`, aligned to the **element**. The result
is `Unit`.

- **Args**: `(buf, i)` as `Load`; the receiver `v` is the stored vector. Sema
  assembles the HIR args as `[buf, idx, v]`.
- **Sema**: `vector_builtins/memory.rs::build_store`.
  `VectorOp::has_side_effect()` is true, so the call is never treated as
  side-effect-free.
- **Codegen**: `vector_builtins/memory.rs::lower_store`:
  1. `compute_index_gep` for a *place* (the lanes land in the buffer, not in a
     copy of it);
  2. `store <L x elem> %v, ptr %gep`;
  3. `settle_lane_access`, as for `Load`;
  4. returns the `Unit` placeholder, so value flow stays uniform with scalar
     statements.

## `StoreCompressed` — `v.storeCompressed(buf, i, mask)`

The lanes of `v` whose `mask` lane is non-zero, written one after another from
`&buf[i]` in lane order; nothing else is written. It is the packing step of a
sparse output — the non-zero coefficients of a block, the matches of a scan.

- **Args**: `(buf, i, mask)`, `buf` and `i` as for `Store`; `mask` is `v`'s
  integer-mask shape (`shape.integer_mask()`, the shape `v.eq(w)` answers),
  **E0716** otherwise.
- **Result**: `Unit`. How many lanes landed is `mask.movemask()`'s popcount,
  which the caller computes when it needs it.
- **Sema**: `vector_builtins/memory.rs::build_store_compressed` (HIR args
  `[buf, idx, mask, v]`); `has_side_effect()` is true.
- **Codegen**: `vector_builtins/memory.rs::lower_store_compressed` —
  `compute_index_gep` (unchecked, on `Store`'s contract), `icmp ne mask, 0`,
  then `llvm.masked.compressstore.v<L><t>`. An intrinsic call carries no
  `!tbaa`. AVX-512 VBMI2 selects `vpcompressw` / `vpcompressb`, AVX-512F
  `vpcompressd` / `vpcompressq`; a target without one gets LLVM's scalarised
  expansion.

## Dispatch and receiver conventions

The receiver names the form a program writes:

| Receiver | Ops |
|---|---|
| vector **type name** | `Splat`, `Load` (`select` and the conversions share this form) |
| bare constructor | `LiteralConstruct` |
| **instance** | `Store`, `StoreCompressed` |

Spelling an instance op with a type name is **E0714**
(`vector_op_needs_instance_receiver`); spelling a type-name op on a value is
**E0714** (`vector_op_needs_type_receiver`).

## See also

- [`../vec-types.md`](../vec-types.md) — supported `(elem, lanes)` shapes
- [`../cpu-dispatch.md`](../cpu-dispatch.md) — the runtime kernels cover `Fma` and the float reductions only; `Load`, `Store` and `StoreCompressed` are inline LLVM IR on every shape

Samples: `tests/samples/compile_pass/simd/load_store_reduce.axle` (load and
store end to end), `tests/samples/compile_pass/simd/movemask_and_compress.axle`
(`storeCompressed`), `tests/samples/compile_pass/simd/vector_access_element_aligned.axle`
(alignment at odd indices), `tests/samples/compile_pass/simd/lane_access_alias_tag.axle`
(the alias tag), `tests/samples/compile_fail/simd/store_compressed_mask_shape.axle`
(the mask shape check) and `tests/samples/compile_fail/simd/vector_literal_lane_mismatch.axle`
(E0717). The alignment of a lane access is pinned by the IR guard
`crates/6-tools/axle_cli/tests/integration/vector_access_align_ir.rs`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A hand-written vector `load` / `store` carries no bounds guard | by design: the builtin is `BoundsCheckPolicy::Elided`, because a check on `i` alone would not cover lanes `i+1..i+L`, so the caller owns the index | none planned; the auto-vectorizer's precheck (`hir_passes/loops/auto_vectorize/bounds.rs`) is the one place that restates the guard |
| `storeCompressed` on targets without an AVX-512 compress store | lowered by LLVM as a scalarised expansion, not a dedicated instruction | a target-specific lowering in `axle_codegen_lowering/src/vector_builtins/memory.rs` if a measured case needs it |
