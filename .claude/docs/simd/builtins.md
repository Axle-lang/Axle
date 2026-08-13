# SIMD builtins — every `VectorOp` variant end-to-end

Each of the 14 [`axle_hir::VectorOp`] variants is documented below
with its surface syntax, sema arity / arg validators, codegen
lowering (LLVM op or runtime trampoline), result type, and the error
codes it can mint.

`HirCallTarget::VectorBuiltin { shape: VectorShape, op: VectorOp }` is
the single HIR variant covering every SIMD op (sema's `make_vec_call`
builds it, codegen's `vector_builtins::lower` consumes it).

## Surface API at a glance

```axle
// Broadcast a scalar to every lane.
let v : f64x4 = f64x4.splat(0.0);

// Literal-list constructor — exactly `lanes` args of the lane scalar.
let v : f64x4 = f64x4(1.0, 2.0, 3.0, 4.0);

// Typed `<lanes x elem>` load / store at `&buf[i]`, element-aligned. `load`
// fabricates a vector (type-name receiver); `store` acts on one (value).
let v : f64x4 = f64x4.load(buf, i);
v.store(buf, i);

// Elementwise arithmetic — operands must share `(elem, lanes)`.
let s : f64x4 = a + b;
let p : f64x4 = a * b;
let d : f64x4 = a - b;
let q : f64x4 = a / b;
let r : f64x4 = a % b;

// Fused multiply-add (float lanes only — E0718 on integer lanes).
let r : f64x4 = a.fma(b, c);                 // a * b + c

// Horizontal reductions to the lane scalar.
let total : f64 = v.sum();
let hi    : f64 = v.max();
let lo    : f64 = v.min();

// Masked blend — receiver is the mask's value shape, so `select` keeps
// the type-name form.
let blended : f64x4 = f64x4.select(mask, a, b);

// Lane permutation by a compile-time const index vector.
let rev : f64x4 = v.shuffle([3, 2, 1, 0]);

// Lane equality — result carries `-1` in matching lanes, `0` elsewhere.
let m : i32x4 = a.eq(b);

// Pack each lane's MSB into the low `lanes` bits of an `i32` (integer
// lanes only — a float-lane receiver is rejected with E0718).
let bits : i32 = m.movemask();

// Lane extraction — pull lane `k` out as the scalar `elem`. `k` is a
// const in `[0, lanes)` (sema-checked). Three equivalent spellings.
let x2 : f64 = v[2];               // index form
let x0 : f64 = v.lane(0);          // instance form
let xs : f64 = f64x4.lane(v, 1);   // static form

// Lane insertion — a NEW vector equal to `v` with lane `k` set to `x`
// (`v` is unchanged; SSA value).
let w : f64x4 = v.withLane(2, 9.0);
```

> **Receiver convention.** Operations on an existing vector take the
> **value** as the receiver — `v.sum()`, `a.fma(b, c)`,
> `v.store(buf, i)`, `v.lane(k)`, `v.withLane(k, x)` — dispatched by
> `method.rs`'s `Vec` branch via `vector_builtins::dispatch_vec_instance`
> (keyed on the receiver's `HirType::Vec`). Producers that fabricate a
> vector (`splat`, `load`, and the bare `f32x8(…)` literal constructor)
> take the **vector type name** — `f32x8.splat(0.0)` — keyed on the
> receiver *name* (`Identifier("f32x8")`) by `try_vector_method` /
> `try_vector_construct`. `Select` keeps the type-name form too (its
> receiver is the *mask*, an integer shape). The type-name spelling of
> an instance op (`f64x4.sum(v)`, `f64x4.store(buf, i, v)`, …) is
> **rejected** with E0714 (`vector_op_needs_instance_receiver`) — the
> value receiver is the single canonical surface. `v[k]` is the index
> sugar for `v.lane(k)`, intercepted in `mem::collections::index_access`
> before the array path.

See [`vec-types.md`](vec-types.md) for the supported `(elem, lanes)`
shapes.

## Dispatch model

Sema routes every surface form through `make_vec_call`, which:

1. flips `HirProgram::uses_simd = true` (gates the
   `__axle_simd_init` call in `main`);
2. builds `HirExpr::Call { target: HirCallTarget::VectorBuiltin { shape, op }, args }`
   with the per-op result type (see the per-op table below).

Detection at the call site:

| Source | Sema entry |
|---|---|
| `Tx<L>.method(args)` (producers + `select` + literal) | `vector_builtins::try_vector_method` (off `dispatch::calls::method_call`) |
| `v.method(args)` (value receiver) | `vector_builtins::dispatch_vec_instance` (off `method_call`'s `Vec` branch, via `vec_shape`) |
| `v[k]` (lane index sugar) | `vector_builtins::build_lane_extract` (off `mem::collections::index_access`) |
| `Tx<L>(args…)` (literal-list) | `vector_builtins::try_vector_construct` (off `dispatch::calls::function_call`) |
| `vec ⊕ vec` (arith) | `expr::binary::arith::check` — see [`vector-arith.md`](vector-arith.md) |

`vector_builtins/mod.rs` resolves `method` → `VectorOp` via
`method_to_op`. The type-name path `dispatch_method` handles only the
producers + `select` (delegating to `splat.rs` / `memory.rs::build_load`
/ `blend.rs::build_select`) and rejects every instance op's type-name
spelling with **E0714**. The instance path `dispatch_vec_instance`
validates the value-receiver ops inline, assembling the HIR args in the
order codegen reads them (e.g. `v.store(buf, i)` → `[buf, idx, v]`) and
rejecting producers + `Select` with **E0714**; it defers the lane ops to
the SSOT builders `lane::build_lane_extract` / `build_lane_insert`
(shared with the index `v[k]` form) and the movemask shape check to
`mask::check_movemask_shape`. Shared validators live in `shape.rs`
(`type_matches_scalar`, `check_array_buf_arg`, `check_integer_index_arg`,
`check_shuffle_indices_arg`).

Codegen's `vector_builtins/mod.rs::lower` mirrors the same split —
one match arm per `VectorOp` calling into the matching file.

## Result-type table

`make_vec_call` derives the result `HirType` from `shape` + `op`:

| Op | Result |
|---|---|
| `Splat`, `Load`, `Fma`, `Select`, `Shuffle`, `LiteralConstruct`, `Insert` | `Vec<elem, lanes>` (= `shape.vec()`) |
| `Eq` | integer-mask `Vec<int_elem, lanes>` (= `shape.integer_mask().vec()`) — `f32xN` → `i32xN`, `f64xN` → `i64xN`; integer shapes stay themselves |
| `Sum`, `Max`, `Min`, `Extract` | `elem` (= `shape.elem.to_hir_type()`) |
| `Store` | `Unit` |
| `Movemask` | `i32` |

## Per-op specification

### `Splat` — `Tx<L>.splat(v)`

Broadcast a single scalar to every lane.

- **Arity**: 1.
- **Args**: `(v : elem)` — sema checks via `type_matches_scalar`; mismatch fires **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_splat`.
- **Codegen**: `vector_builtins/splat.rs::lower_splat`:
  1. `insertelement undef, v, i32 0` → 1-lane scratch;
  2. `shufflevector scratch, undef, <lanes x i32> zeroinitializer` → broadcast.
  - LLVM lowers the shuffle to the host's broadcast instruction
    (`vbroadcastss` on AVX, `dup` on NEON, `pshufd` on SSE2, …).

### `LiteralConstruct` — `Tx<L>(v0, v1, …, v{L-1})`

Bare type-name constructor; not a method.

- **Arity**: exactly `lanes`. Mismatch fires **E0717** (`vector_literal_lane_mismatch`).
- **Args**: each `v_i : elem` — per-arg `type_matches_scalar`; per-mismatch **E0716**.
- **Sema**: `vector_builtins/splat.rs::build_literal_construct` (reached from `try_vector_construct`).
- **Codegen**: `vector_builtins/splat.rs::lower_literal_construct` — chained `insertelement undef, v_i, i32 i` over each lane.

### `Load` — `Tx<L>.load(buf, i)`

Typed `<L x elem>` load at `&buf[i]`, aligned to the **element**.

- **Arity**: 2.
- **Args**: `(buf : elem[] | elem[N], i : integer)`. `check_array_buf_arg` peels indexable types and checks the element type (E0716 on mismatch); `check_integer_index_arg` accepts any integer width (codegen widens to `i64` via `compute_index_gep`).
- **Sema**: `vector_builtins/memory.rs::build_load`.
- **Codegen**: `vector_builtins/memory.rs::lower_load`:
  1. `compute_index_gep` (the same helper scalar `buf[i]` uses) — handles static and dynamic arrays uniformly;
  2. `load <L x elem>, ptr %gep`;
  3. `inst.set_alignment(elem_align_bytes(elem))` — sema pins `buf` to `elem[]` / `elem[N]` for the lane's own element type, and `i` is a free element index, so the address is `base + i·sizeof(elem)` and its guaranteed alignment is `gcd(align(base), sizeof(elem))` = the element alignment (every backing tier aligns the base to at least the element). Claiming the *vector*'s alignment would be unsound for an arbitrary `i`; claiming `1` is sound but false — it asserts the address may be odd, which a strict-align target has to legalise against. The number is `array::layout::elem_align_bytes`, the same one `attach_alloc_align` stamped on the allocation, so the access can never claim more than the buffer promised. An `i8x16` load over the SwissTable's `i8[]` control bytes therefore still reads `align 1`, by the formula rather than a carve-out.

### `Store` — `v.store(buf, i)`

Typed `<L x elem>` store at `&buf[i]`, aligned to the **element**. Result is `Unit`.

- **Arity**: 3.
- **Args**: `(buf : elem[] | elem[N], i : integer, v : Vec<elem, lanes>)`. Same buf/idx checks as `Load`; `v` validated via `shape.matches_vec`.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance` (args assembled as `[buf, idx, v]`). `VectorOp::has_side_effect() == true` — codegen will NOT treat the call as side-effect-free.
- **Codegen**: `vector_builtins/memory.rs::lower_store`:
  1. `compute_index_gep`;
  2. `store <L x elem> %v, ptr %gep`;
  3. `inst.set_alignment(elem_align_bytes(elem))` — see `Load`;
  4. Returns `i8 0` (the canonical `Unit` value) so value-flow stays uniform with scalar statements.

### `Fma` — `a.fma(b, c) = a * b + c`

Fused multiply-add — float lanes only.

- **Arity**: 3.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance`:
  - `!shape.elem.is_float()` → **E0718** (`vector_op_requires_float`).
  - Per-arg `shape.matches_vec` → **E0716** on shape mismatch.
- **Codegen**: `vector_builtins/fma.rs::lower_fma`:
  - **Runtime kernel path** (when `has_runtime_kernel(shape)` — see below). Allocates 4 entry-block `alloca <L x elem>` slots (`a`, `b`, `c`, `out`), spills the three input vectors, calls `__axle_simd_fma_<elem>x<lanes>(a*, b*, c*, out*)`, reloads from `out`. The symbol is built via `axle_common::abi::symbol::simd_fma_symbol(elem_tag, lanes)`.
  - **Inline intrinsic path** (every other shape). Declares `llvm.fma.v<lanes>f<bits>` lazily via `labels::ll_fma_intrinsic` and emits a `call` with the three vector args. LLVM legalises per the compile-time `target-features` baseline.

The four runtime-kernel shapes are exactly `f32x4`, `f32x8`,
`f64x2`, `f64x4` — codified in `vector_builtins/mod.rs::has_runtime_kernel`.

### `Sum` — `v.sum()`

Horizontal reduce-add to the lane scalar.

- **Arity**: 1.
- **Args**: `(v : Vec<elem, lanes>)`.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance` (receiver-only; shared with `Max` / `Min`).
- **Codegen**: `vector_builtins/reduce.rs::lower_sum`:
  - **Runtime kernel path** (float lane + `has_runtime_kernel`). Spills `v` to alloca, scalar output alloca, calls `__axle_simd_reduce_fadd_<elem>x<lanes>(in*, out*)`, reloads. Symbol built via `simd_reduce_symbol(op_tag, elem_tag, lanes)` where `op_tag` comes from `VectorOp::reduce_op_tag()` (`Sum → "fadd"`).
  - **Inline float path**. `llvm.vector.reduce.fadd.v<lanes>f<bits>` with a `0.0` accumulator seed.
  - **Inline integer path**. `llvm.vector.reduce.add.v<lanes>i<bits>` — no accumulator (matches LLVM's integer reducer signature).

### `Max` / `Min` — `v.max()` / `v.min()`

Horizontal reduce-max / reduce-min.

- **Arity**: 1; same arg shape as `Sum`.
- **Sema**: shared with `Sum` in `dispatch_vec_instance`.
- **Codegen**: `vector_builtins/reduce.rs::lower_reduce_minmax`:
  - **Runtime kernel path** (float lane + `has_runtime_kernel`). Same `__axle_simd_reduce_<op>_…` symbol family with `op_tag` = `"fmax"` / `"fmin"`.
  - **Inline float path**. `llvm.vector.reduce.fmax/fmin.v<lanes>f<bits>`.
  - **Inline integer path**. The lane signedness picks the opcode (`shape.elem.is_signed()`): signed lanes emit `llvm.vector.reduce.smax/smin.v<lanes>i<bits>`, unsigned lanes (`u8x16`, …) emit `umax/umin`. The four intrinsic factories are `labels::ll_reduce_{smax,smin,umax,umin}_intrinsic`.

### `Select` — `Tx<L>.select(mask, a, b)`

Masked blend.

- **Arity**: 3.
- **Args**:
  - `mask : Vec<int_lanewidth, lanes>` — sema computes the integer mask shape via `shape.integer_mask()` (`f32xN ↔ i32xN`, `f64xN ↔ i64xN`, integer-elem shapes mask to themselves) and rejects mismatches with **E0716** tagged `"select"`.
  - `a`, `b : Vec<elem, lanes>` — rejected with **E0716** tagged `"select (a)"` / `"select (b)"` for per-operand attribution.
- **Sema**: `vector_builtins/blend.rs::build_select`.
- **Codegen**: `vector_builtins/blend.rs::lower_select`:
  1. `icmp ne <mask vector>, 0` → collapses the integer mask to `<lanes x i1>`;
  2. `select <Nxi1>, <NxT> a, <NxT> b` → blended `<NxT>`.
  - LLVM lowers to `blendv*` / `vpblendvb` on x86, masked moves on AVX-512, conditional select on NEON.

### `Shuffle` — `v.shuffle(indices)`

Permute lanes of `v` by a compile-time const `i32[lanes]` index array.

- **Arity**: 2.
- **Args**:
  - `v : Vec<elem, lanes>` — **E0716** on shape mismatch.
  - `indices : i32[lanes]` (static-size array of `i32`), written as an
    inline literal (`v.shuffle([0, 1, 3, 2])`). `check_shuffle_indices_arg`
    verifies the surface type, then requires the argument to be an
    `ArrayInit` literal — any other expression shape (a variable, a field
    access, a call) is rejected with **E0716**
    (`vector_shuffle_index_not_const`), since proving a `let`-bound array
    constant would need sema to track invalidation on reassignment, which
    it does not for arrays. Each literal element is then const-folded via
    `int_eval::try_eval`: a non-const-foldable element is rejected with
    the same **E0716**, and a value outside `[0, lanes)` is rejected
    with **E0716** (`vector_shuffle_index_out_of_range`). The range is the
    vector's own lanes because `lower_shuffle` emits
    `shufflevector(v, undef, mask)` — a mono-vector permute; an index in
    `[lanes, 2·lanes)` would select the `undef` operand and poison that lane.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance` via `shape::check_shuffle_indices_arg`, which returns the folded lane values instead of a bare bool. The dispatcher re-wraps those values into a fresh `VectorBuiltin { shape: i32xL, op: LiteralConstruct }` node that replaces the raw source array before the call is built — the mask that reaches codegen is always a `VectorBuiltin` call, never the literal array HIR.
- **Codegen**: `vector_builtins/blend.rs::lower_shuffle`:
  - `shufflevector v, undef, <indices>`. LLVM requires the mask operand to be a **constant** `<lanes x i32>` vector. The materialised `LiteralConstruct` mask lowers through `splat::lower_literal_construct`, whose `insertelement` chain over literal operands folds to a genuine LLVM constant vector at build time (inkwell's default `ConstantFolder`); a mask that still reaches codegen as anything other than a `VectorValue` is a sema↔codegen drift, rejected with the typed internal error `VECTOR_SHUFFLE_MASK_NOT_VECTOR`.

### `Eq` — `a.eq(b)`

Lane-wise equality. Result is the **integer-mask** shape
`shape.integer_mask()` — `f32xN` → `i32xN`, `f64xN` → `i64xN`, integer
shapes unchanged. Sema stamps that shape on the call type and codegen
emits the matching `sext`, so the two crates agree.

- **Arity**: 2.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: validated inline in `vector_builtins/mod.rs::dispatch_vec_instance`.
- **Codegen**: `vector_builtins/cmp.rs::lower_eq`:
  - Float lanes: `fcmp oeq` (**O**rdered — both operands non-NaN) → `<Nxi1>`.
  - Integer lanes: `icmp eq` → `<Nxi1>`.
  - Both followed by `sext <Nxi1>` to the **integer-mask** lane width
    (`shape.integer_mask()`): for float lanes the bit-equivalent integer
    vector (`f32xN` → `i32xN`, `f64xN` → `i64xN`), since `sext` into a
    float vector is illegal IR; for an already-integer shape the mask
    shape equals the operand shape. The result carries `-1`
    (all-bits-set) in matching lanes and `0` elsewhere.
  - The shape design is deliberate: the `-1 / 0` integer mask feeds
    directly into [`Movemask`] without an intermediate bitcast. When the
    consumer *is* a `Movemask`, the mask is never read as a mask and the
    two collapse into [`EqMovemask`] below.

### `Movemask` — `v.movemask()`

Pack each lane's MSB into the low `lanes` bits of an `i32`. Canonical
post-comparison reducer for SwissTable probing.

- **Arity**: 0 (receiver only — `v.movemask()`).
- **Args**: the receiver `v : Vec<elem, lanes>`. **Integer lanes only**: a float-lane receiver is rejected in sema with **E0718** (`vector_op_requires_float`, reframed as integer-only) — codegen's MSB pack (`icmp slt v, 0`) has no float-lane sign-bit bitcast. Above 32 lanes the mask cannot fit the result `i32`, rejected with **E0727** (`movemask_lanes_exceed_i32`). Float-lane support would need a sign-bit bitcast to the integer-lane shape before the compare; the path is intentionally deferred.
- **Sema**: receiver-shape check in `vector_builtins/mask.rs::check_movemask_shape`, called from `dispatch_vec_instance`. The integer-lanes-only restriction is enforced there, not through `VectorOp::requires_float()` (that predicate names only `Fma`, the one float-restricted op).
- **Codegen**: `vector_builtins/mask.rs::lower_movemask`:
  1. `icmp slt v, 0` → `<lanes x i1>` (bit set ⇔ lane MSB was set);
  2. `bitcast <lanes x i1>` → `i<lanes>` (via `Context::custom_width_int_type(NonZeroU32::new(lanes))`);
  3. `zext i<lanes>` → `i32`.
  - LLVM folds the chain to the host's native bit-mask instruction
    (`pmovmskb` for `i8x16`, NEON `vqmovn` / `vshrn` shapes, etc.).

### `EqMovemask` — no surface spelling

`a.eq(b).movemask()` fused into one node by
`hir_passes::peephole::vector::fold`. There is no method for it: sema
builds the `Eq` and the `Movemask` from the surface as usual, and the pass
rewrites the composition.

The pair round-trips through the lane width for nothing. `Eq` owes its
consumers a `-1 / 0` mask, so it `sext`s its `<lanes x i1>` up; `Movemask`
accepts any integer-lane vector, so it recovers a `<lanes x i1>` with
`icmp slt v, 0`. Against a comparison result both steps are the identity.

- **Args**: the `Eq`'s two operands. **Result**: the `Movemask`'s `i32`.
- **Integer lanes only.** A float `Eq` reports its mask in the
  bit-equivalent integer shape, so one node cannot carry both the compare
  shape and the pack shape; those pairs keep the two-node form.
- **Codegen**: `vector_builtins/mask.rs::lower_eq_movemask` — `icmp eq`
  then the shared `pack_lane_bits` (`bitcast` + `zext`). Three
  instructions where the composition emits five, in the SwissTable probe
  loop: `hashset_intensive` −14 lines and `hashmap_string` −10 in the
  pre-LLVM module, with the `-O3` output unchanged.
- Reaching the surface dispatcher with this op is an invariant breach and
  surfaces `vector_op_has_no_method_form`, the same internal diagnostic
  `LiteralConstruct` uses.

### `Extract` — `v[k]` / `v.lane(k)`

Pull the scalar in lane `k` out of a vector (`extractelement`).

- **Arity**: the index `v[k]` and instance `v.lane(k)` forms take 1
  trailing arg (`k`).
- **Args**: `k` must be an integer that const-folds (via
  `int_eval::try_eval`) to a value in `[0, lanes)`. A non-integer fires
  **E0716** (`vector_method_arg_type`); a non-const fires **E0716**
  (`vector_lane_index_not_const`); out-of-range fires **E0716**
  (`vector_lane_index_out_of_range`).
- **Sema**: `vector_builtins/lane.rs::build_lane_extract` (the SSOT,
  shared by the index and instance spellings).
- **Codegen**: `vector_builtins/extract.rs::lower_extract` —
  `extractelement <lanes x elem> %v, %k`. Codegen reads the already-typed
  index expression directly; the const-ness was decided in sema
  (CONV-001).
- **Result**: the lane scalar `elem`.

### `Insert` — `v.withLane(k, x)`

Non-destructive lane insertion: a NEW `Vec<elem, lanes>` equal to `v`
with lane `k` replaced by `x` (`insertelement`). The original `v` is an
unchanged SSA value.

- **Arity**: the instance form `v.withLane(k, x)` takes 2 trailing args
  (`k`, `x`).
- **Args**: `k` validated identically to `Extract`; `x` must be the lane
  scalar (`type_matches_scalar`, **E0716** on mismatch).
- **Sema**: `vector_builtins/lane.rs::build_lane_insert` (SSOT).
- **Codegen**: `vector_builtins/insert.rs::lower_insert` —
  `insertelement <lanes x elem> %v, %x, %k`.
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).

## Errors — E0714 … E0718

| Code | Factory (`axle_sema::error::msg::simd`) | Trigger |
|---|---|---|
| **E0714** | `vector_method_unknown(vec_type, method)` | `f32x8.frobnicate()` — method name not in the table |
| **E0714** | `vector_op_needs_instance_receiver(vec_type, method)` | `f32x8.sum(v)` — the type-name spelling of an instance op (use `v.sum()`) |
| **E0715** | `vector_method_arity(vec_type, method, expected, got)` | `a.fma(b)` — wrong number of arguments |
| **E0716** | `vector_method_arg_type(vec_type, method, expected, got)` | `a.fma(b, 7)` — arg type mismatch |
| **E0716** | `vector_lane_index_out_of_range(vec_type, idx, lanes)` | `v[4]` on an `f64x4` — lane index outside `[0, lanes)` |
| **E0716** | `vector_lane_index_not_const(vec_type)` | `v[i]` with a non-const `i` — dynamic lane access unsupported |
| **E0716** | `vector_shuffle_index_out_of_range(vec_type, idx, lanes)` | `v.shuffle([4, …])` with a literal index outside `[0, 2·lanes)` |
| **E0716** | `vector_shuffle_index_not_const(vec_type)` | `v.shuffle(idx)` with a variable mask, or a literal element that doesn't const-fold — the `shufflevector` mask must be an inline compile-time constant |
| **E0717** | `vector_literal_lane_mismatch(vec_type, expected, got)` | `f32x8(1.0, 2.0)` — literal-list arity ≠ `lanes` |
| **E0718** | `vector_op_requires_float(vec_type, op)` | `a.fma(b, c)` on `i32x4` (float-only), or `v.movemask()` on float lanes (integer-only) |
| **E0727** | `movemask_lanes_exceed_i32(vec_type, lanes)` | `v.movemask()` on a > 32-lane shape (`i8x64`) — the mask can't fit an `i32` |

Diagnostic recovery: every per-op `build_*` returns a typed `Error`
HIR expression (with the per-op result type) on rejection so
downstream passes keep walking the program. `walk_args_for_errors`
descends into the arguments to collect any nested diagnostics before
the recovery node returns.

## Codegen invariants — `axle_codegen::error::msg::*`

Codegen never user-facing-rejects a `VectorBuiltin` op — every sema
clean path must produce a lowerable HIR. When sema regresses,
codegen surfaces the breach through one of:

- `VECTOR_BUILTIN_ARITY_LEAKED_PAST_SEMA` — arity mismatch (sema's
  `vector_method_arity` should have rejected).
- `VECTOR_BUILTIN_FMA_INTEGER_LEAKED_PAST_SEMA` — integer-lane FMA
  reached codegen (sema's E0718 path should have rejected).
- `VECTOR_BUILTIN_BAD_LANE_TYPE` — the `HirType::Vec` did not map to
  an LLVM vector type, or `Movemask` was called on a float-lane
  shape that codegen does not lower today.
- `VECTOR_BUILTIN_ALIGN_OVERRIDE_FAILED` — the element-alignment `set_alignment`
  call on a `Load` / `Store` instruction failed (inkwell API drift).
- `VECTOR_BUILTIN_NO_BASIC_VALUE` — an intrinsic call returned a
  non-basic value (LLVM API drift).
- `VECTOR_BUILTIN_UNSUPPORTED_OP` — `reduce_op_tag()` returned `None`
  for a reducer that reached `emit_runtime_reduce` (would only fire
  if `lower_sum` / `lower_reduce_minmax` were given a non-reducer
  `VectorOp` by mistake).

These are `internal_err` markers — they raise `CodegenError::Internal`
and are intended to fail-loud during testing. Production builds rely
on sema rejecting bad shapes earlier.

## Conventions enforced by CI watchdogs

- LLVM SSA labels (`"vec.fma"`, `"vec.load"`, …) live in
  `axle_codegen::labels::LL_VEC_*`. `check_no_inline_ll_label.sh`
  rejects any hand-typed `"vec.…"` string.
- LLVM intrinsic names go through `labels::ll_*_intrinsic` factories.
- Runtime trampoline symbol names go through
  `axle_common::abi::symbol::{SIMD_INIT, simd_fma_symbol, simd_reduce_symbol}`.
  `check_no_inline_abi_symbol.sh` rejects any hand-typed
  `"__axle_simd_*"` string in compiler crates.
- Lane scalar name (`"f32"`, `"i64"`, …) is always read from
  `VectorElem::name()` — never re-derived locally in either sema or
  codegen.

## See also

- [`vec-types.md`](vec-types.md) — `HirType::Vec`, parser, shape helpers
- [`vector-arith.md`](vector-arith.md) — `a + b` etc.
- [`cpu-dispatch.md`](cpu-dispatch.md) — the runtime trampoline implementation
- [`../errors/catalogue.md`](../errors/catalogue.md) §"SIMD vector method dispatch"
- `tests/samples/compile_pass/simd/{splat_fma_sum,load_store_reduce,dot_product,lane_extract,withlane_roundtrip,instance_reduce}.axle` — working end-to-end fixtures

[`axle_hir::VectorOp`]: ../../../crates/0-base/axle_hir/src/expr/vector_op.rs
[`Movemask`]: #movemask--vmovemask
