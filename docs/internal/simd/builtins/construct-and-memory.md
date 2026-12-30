# Construct and memory operations

**What.** The operations that build a vector from scalars or move it to and from memory: `Splat`, `LiteralConstruct`, `Load`, `Store`, `StoreCompressed`, and three forms sema builds without a surface spelling: `Gather`, `GatherAddresses` and `LoadInterleaved`.

**Why.** A load or store on a lane group must state its alignment and its alias class exactly, or the optimiser reorders accesses that touch the same bytes.

**How.** Each operation computes one element address, then emits one vector load, store or broadcast with its alignment and metadata set.

| Op | Surface | Receiver | Arguments | Result | Lowers to |
|---|---|---|---|---|---|
| `Splat` | `Tx<L>::splat(v)` | type name | `v : elem` | `Tx<L>` | `insertelement` + zero-mask `shufflevector` |
| `LiteralConstruct` | `Tx<L>(v0, …)` | none (bare constructor) | exactly `L` of `elem` | `Tx<L>` | `insertelement` chain |
| `Load` | `Tx<L>::load(buf, i)` | type name | `buf : elem[] \| elem[N]`, `i : integer` | `Tx<L>` | `load <L x elem>` |
| `Store` | `v.store(buf, i)` | instance | `buf`, `i` as `Load` | `Unit` | `store <L x elem>` |
| `StoreCompressed` | `v.storeCompressed(buf, i, mask)` | instance | `buf`, `i`, `mask` | `Unit` | `llvm.masked.compressstore` |
| `Gather` | none: built by `gather_literal` | none | `buf`, one index per lane | `Tx<L>` | `llvm.masked.gather`, or a load and `insertelement` per lane |
| `GatherAddresses` | none: built by `gather_addresses` | none | one `i64` address per lane | `Tx<L>` | `llvm.masked.gather` over `inttoptr` pointers, or an unaligned load and `insertelement` per lane |
| `LoadInterleaved { stride, member }` | none: built by `auto_vectorize` | none | `buf`, `i` | `Tx<L>` | one wide `load` + `shufflevector` |

Every argument mismatch is **E0716**; a wrong argument count is **E0715**
(`vector_method_arity`), except `LiteralConstruct`'s **E0717**.

## `Splat` — `Tx<L>::splat(v)`

Broadcast one scalar to every lane.

- **Args**: `v : elem`, checked by `type_matches_scalar` — exact, signedness
  included. A bare integer literal adopts the lane type when it fits
  (`adopt_lane_literal`); one that does not fit is reported against the lane
  type, not truncated. A bare float literal adopts an `f32` lane the way an
  `f32` binding adopts it (`literals::adopt_float_literal_width`), so
  `f32x8::splat(0.5)` needs no cast; a value computed as an `f64` is still
  refused. The literal constructor and `withLane` share the rule.
- **Sema**: `vector_builtins/splat.rs::build_splat`.
- **Codegen**: `vector_builtins/lanes/splat.rs::lower_splat`:
  1. `insertelement poison, v, i32 0` into a scratch vector;
  2. `shufflevector scratch, poison, zeroinitializer` — the broadcast. The
     unread lanes are `poison`, LLVM's canonical spelling, rather than `undef`,
     which still names "some value" and keeps it alive through folds.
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
- **Codegen**: `vector_builtins/lanes/splat.rs::lower_literal_construct` — chained
  `insertelement poison, v_i, i32 i`, one per lane, named `vec.literal`. Over literal operands the
  chain folds to a constant vector, which is how `shuffle` gets its mask.

## `Gather` — a literal list that reads one buffer

No source spelling: the pass `hir_passes::idioms::gather_literal` rewrites a
`LiteralConstruct` into `Gather` when every lane is `buf[i_k]`
(`HirExpr::gather_lanes`, `axle_hir::query::gather_lanes`). It runs in the
post-check half, after `inline_trivial`, on its own toggle
(`Transform::GatherLiteral`), and is `Optimise`: left out, the list evaluates the
same reads lane by lane.

```text
Tx<L>(t[a], t[b + 1], …, t[z])         one binding, one element type, L lanes
        │  gather_lanes accepts
        ▼
Gather(t, a, b + 1, …, z)              args [buf, i0, …, i{L-1}]
        buffer_len = N                 seeded by the pass, always a constant
```

| A lane qualifies when | Why the gate reads towards declining |
|---|---|
| it is `Index` over the same `Local` or `Param` as the others | any other receiver may name another buffer each time it is evaluated |
| the buffer's count is a constant (`T[N]`) | the call stores a constant count, not a header read |
| its guard is `Checked` or `Elided`, never `Waived` | a gather would trap where an `unsafe` read did not |
| its index is a signed integer, pure arithmetic over bindings and literals that cannot trap (`HirExpr::can_be_discarded`) | reads no memory and calls nothing, so no lane's evaluation changes what another reads; a division that may trap would be evaluated ahead of the guards of the lanes before it |
| the element type is the lane's own | no conversion hides between the read and the lane |

- **Guards**: every lane is checked against the stamped count, in lane order, by
  the helper a scalar `buf[i]` uses (`compute_index_gep`, policy `Checked`),
  before any element is read. A lane whose original guard sema had elided is
  checked anyway, which only adds a compare; a lane out of range traps first,
  as the list written lane by lane did.
- **Codegen**: `vector_builtins/buffers/gather.rs::lower_gather` picks a
  `GatherForm` from the build's target (`cg.opts.simd.has_avx2`):

  | Build target | Lowers to |
  |---|---|
  | has AVX2 | `llvm.masked.gather.v<L><t>.v<L>p0` over the vector of lane addresses, every lane enabled |
  | otherwise | one element load (element-aligned, alias-tagged) and one `insertelement` per lane |

- **Alias class**: `access_bytes` stamps the call as it does a `load` (the op
  `addresses_buffer`); the intrinsic carries no `!tbaa`, the per-lane loads do.

Not reached: a buffer whose count lives only in its header (`T[]`), a lane that
calls a function the trivial inliner does not open, and a lane that
dereferences a raw address, which has no buffer to name. Those lists stay the
`insertelement` chain, except the raw-address case below.

Samples: `tests/samples/compile_pass/simd/gather_literal_agrees.axle` (lanes out
of order against the scalar loop), `gather_literal_out_of_bounds_traps.axle` (a
lane past the table traps).

## `GatherAddresses` — a literal list of raw reads

No source spelling: the pass `hir_passes::idioms::gather_addresses` rewrites a `LiteralConstruct` into `GatherAddresses` when every lane is a call to a *raw reader*: a function whose whole body is one read of a scalar through its only `i64` argument (`fn readWord(addr : i64) : u32 { unsafe { let mut p : ptr<u32> = addr as ptr<u32>; return *p; } }`).

The reader is not opened by `inline_trivial` (a `let` and a block are not one return expression), so the call is what the pass sees.

```text
Tx<L>(read(a), read(b + 4), …, read(z))     one reader element, L lanes
        │  raw_gather_addresses accepts
        ▼
GatherAddresses(a, b + 4, …, z)             args [a0, …, a{L-1}], each i64
```

The shape is classified by `axle_hir::query::raw_reader` and
`axle_hir::query::raw_gather`:
`HirFunction::raw_read_element` recognises the reader (the `RawReaders` table
holds every one of the program), and `HirExpr::raw_gather_addresses` the list.
There is no stamped field: the pass derives the table from the bodies it is about
to rewrite, and codegen reads only the op.

| A lane qualifies when | Why the gate reads towards declining |
|---|---|
| it calls a reader whose element is the shape's element | any other callee may do more than read |
| its address is an `i64` that reads no memory, calls nothing and cannot trap | no lane's address depends on what an earlier lane read, and computing every address first changes no fault |

- **No guard**: a raw read has none, so the op has none. A lane's address is the
  program's claim; the gather neither checks nor widens it.
- **Codegen**: `vector_builtins/buffers/gather_raw.rs::lower_gather_addresses`
  evaluates every address, `inttoptr`s each, and picks the same `GatherForm` as
  `Gather`:

  | Build target | Lowers to |
  |---|---|
  | has AVX2 | `llvm.masked.gather.v<L><t>.v<L>p0` over the vector of lane pointers, alignment operand 1 |
  | otherwise | one unaligned element load (no alias tag) and one `insertelement` per lane |

- **Tier**: `Optimise`, own toggle (`Transform::GatherAddresses`); left out, the
  list calls the reader once per lane.

Sample: `tests/samples/compile_pass/simd/gather_addresses_agrees.axle` (lanes out
of order against the scalar loop, the last lane on the table's final word).

## `Load` — `Tx<L>::load(buf, i)`

A typed `<L x elem>` load at `&buf[i]`, aligned to the **element**.

```text
buf : elem[]   [ e0 ][ e1 ][ e2 ][ e3 ][ e4 ][ e5 ][ e6 ][ e7 ] ...
                      ^ i
Tx<L>::load(buf, i)  reads e_i .. e_(i+L-1) as one <L x elem>
```

The index is free, so the lanes can start at any element, and the alignment
claimed is the element's, not the vector's.

- **Args**: `(buf : elem[] | elem[N], i : integer)`. `check_array_buf_arg`
  peels the indexable type and checks the element type; `check_integer_index_arg`
  accepts any integer width (the address computation widens it to `i64`).
- **Sema**: `vector_builtins/memory.rs::build_load`.
- **Codegen**: `vector_builtins/buffers/memory.rs::lower_load`:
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

The number is `aggregates::array::layout::elem_alignment`: the element's **ABI alignment**, read off its LLVM storage type and clamped to what every allocating tier guarantees (an over-aligned element such as an `f64x4` would otherwise claim more than its `malloc`-backed buffer promised).

Because the allocator stamps the same figure, an access never claims more than the buffer. It is written through `Instruction::set_alignment`, which takes a `ProvenAlignment`: a site may lower the claim, never raise it past what the address proves.

An `i8x16` load over the SwissTable's `i8[]` control bytes therefore reads
`align 1`, by the formula rather than a carve-out.

### Alias class

`TbaaTree::attach_lane_access` stamps the element's `!tbaa` — the tag a scalar `buf[i]` states — but only when the call's `CallEffect::buffer_bytes` (stamped by `hir_analyses::access_bytes`, as for an index into `buf`) lets the bytes state a type; a buffer reached through a raw pointer takes none.

A byte lane goes through the byte-buffer word door, the access being `align 1` and wider than a byte. See [metadata](../../codegen/optimization/metadata.md).

## `Store` — `v.store(buf, i)`

A typed `<L x elem>` store at `&buf[i]`, aligned to the **element**. The result
is `Unit`.

- **Args**: `(buf, i)` as `Load`; the receiver `v` is the stored vector. Sema
  assembles the HIR args as `[buf, idx, v]`.
- **Sema**: `vector_builtins/memory.rs::build_store`.
  `VectorOp::has_side_effect()` is true, so the call is never treated as
  side-effect-free.
- **Codegen**: `vector_builtins/buffers/memory.rs::lower_store`:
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
- **Codegen**: `vector_builtins/buffers/memory.rs::lower_store_compressed` —
  `compute_index_gep` (unchecked, on `Store`'s contract), `icmp ne mask, 0`,
  then `llvm.masked.compressstore.v<L><t>`. An intrinsic call carries no
  `!tbaa`. AVX-512 VBMI2 selects `vpcompressw` / `vpcompressb`, AVX-512F
  `vpcompressd` / `vpcompressq`; a target without one gets LLVM's scalarised
  expansion.

## `LoadInterleaved` — one member of consecutive records

Lane `j` is `buf[i + stride * j + member]`. The `stride * L` elements from `i` are
read in **one** wide load, and a `shufflevector` keeps the member the op names.

```text
 buf: r0.0 r0.1 r0.2 │ r1.0 r1.1 r1.2 │ r2.0 …      stride 3, member 1
      └──────────── one wide load ────────────┘
 result: r0.1  r1.1  r2.1  …                         shuffle mask 1 4 7 …
```

- **Builder**: `hir_passes/loops/auto_vectorize/leave/value.rs`, for a loop body
  that reads every member of a record. `MAX_INTERLEAVE_STRIDE` bounds the stride.
- **Guard**: none on the op. The rewritten loop restates the scalar guards once, up
  front, against the last record it reads.
- **Alignment and alias class**: those of `Load`.
- **Codegen**: `vector_builtins/buffers/interleaved.rs::lower_load_interleaved`.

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

Samples: `tests/samples/compile_pass/simd/load_store_reduce.axle` (load and store end to end), `tests/samples/compile_pass/simd/movemask_and_compress.axle` (`storeCompressed`), `tests/samples/compile_pass/simd/vector_access_element_aligned.axle` (alignment at odd indices), `tests/samples/compile_pass/simd/lane_access_alias_tag.axle` (the alias tag), `tests/samples/compile_fail/simd/store_compressed_mask_shape.axle` (the mask shape check) and `tests/samples/compile_fail/simd/vector_literal_lane_mismatch.axle` (E0717).

The alignment of a lane access is pinned by the IR guard `crates/6-tools/axle_cli/tests/integration/vector_access_align_ir.rs`.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A hand-written vector `load` / `store` carries no bounds guard | by design: the builtin is `BoundsCheckPolicy::Elided`, because a check on `i` alone would not cover lanes `i+1..i+L`, so the caller owns the index | none planned; the auto-vectorizer's precheck (`hir_passes/loops/auto_vectorize/bounds.rs`) is the one place that restates the guard |
| `storeCompressed` on targets without an AVX-512 compress store | lowered by LLVM as a scalarised expansion, not a dedicated instruction | a target-specific lowering in `axle_codegen_lowering/src/vector_builtins/buffers/memory.rs` if a measured case needs it |
