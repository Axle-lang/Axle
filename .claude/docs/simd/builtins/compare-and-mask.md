# Comparison, masking, and permutation

**What.** The operations that compare two vectors lane by lane, pack the comparison into a bit mask, blend two vectors by a mask, and rearrange lanes.

**Why.** Comparisons produce masks, and masks drive blends and bit packs. Keeping the mask shape, the blend and the permutation in one page makes the flow from comparison to result easy to follow.

**How.** A comparison answers an integer mask, with `-1` where the relation holds. `Select` and `Movemask` consume that mask. `Shuffle` and `Permute` take constant lane indices.

This page covers eight operations that compare vectors, pack results, blend, and permute: `Eq`, `Lt`, `Gt`, `Movemask`, `EqMovemask`, `Select`, `Shuffle` and its general form `Permute`.

## `Eq` — `a.eq(b)`

Lane-wise equality. Result is the **integer-mask** shape
`shape.integer_mask()` — `f32xN` → `i32xN`, `f64xN` → `i64xN`, integer
shapes unchanged. Sema stamps that shape on the call type and codegen
emits the matching `sext`, so the two crates agree.

- **Arity**: 2.
- **Args**: each `Vec<elem, lanes>`.
- **Sema**: `vector_builtins/instance.rs::build_compare`.
- **Result**: integer-mask `Vec<int_elem, lanes>` (= `shape.integer_mask().vec()`). For float-lane operands, the result is the bit-equivalent integer vector (`f32xN` → `i32xN`, `f64xN` → `i64xN`); integer shapes result in themselves.
- **Codegen**: `vector_builtins/cmp.rs::lower_compare`:
  - Float lanes: `fcmp oeq` (**O**rdered — both operands non-NaN) → `<Nxi1>`.
  - Integer lanes: `icmp eq` → `<Nxi1>`.
  - Both followed by `sext <Nxi1>` to the **integer-mask** lane width
    (`shape.integer_mask()`): for float lanes the bit-equivalent integer
    vector (`f32xN` → `i32xN`, `f64xN` → `i64xN`), since `sext` into a
    float vector is illegal IR; for an already-integer shape the mask
    shape equals the operand shape. The result carries `-1`
    (all-bits-set) in matching lanes and `0` elsewhere.

The `-1 / 0` integer-mask design is deliberate: it feeds directly into
`Movemask` without an intermediate bitcast. When the consumer *is* a
`Movemask`, the two operations fuse into `EqMovemask` (see below).

```text
a.lt(b) ──► icmp / fcmp ──► <lanes x i1> ──► sext ──► integer mask (-1 / 0 per lane)
                                                           ├──► select(mask, a, b)   lane blend
                                                           └──► movemask()          mask word
a.eq(b).movemask() ──► EqMovemask: icmp eq, pack directly (no sext, no widen)
```

## `Lt` / `Gt` — `a.lt(b)` / `a.gt(b)`

Lane-wise `<` and `>`, with `Eq`'s result: the integer-mask shape, `-1` where
the relation holds and `0` elsewhere, so the result feeds `select` and
`movemask` directly.

- **Arity**: 2 (receiver + one operand). A missing operand is **E0715**.
- **Args**: each `Vec<elem, lanes>` of the receiver's exact shape, signedness
  included — `i32x8.gt(u32x8)` is **E0716**, because the two lane types order
  the same bits differently. The type-name spelling `i32x4.lt(a, b)` is
  **E0714**.
- **Sema**: `vector_builtins/instance.rs::build_compare`,
  in the same arm as `Eq` (`check_vec_operands`); result type from
  `return_ty::vector_builtin_return_type` (`shape.integer_mask().vec()`).
- **Codegen**: `vector_builtins/cmp.rs::lower_compare` with
  `LaneRelation::{Less, Greater}` — the lowering `Eq` shares:
  - Integer lanes: `icmp` with the ordering read by the lane's own signedness,
    `IntCmp::ordered(OrderRel::{Lt, Gt}, Signedness::from_signed(shape.elem.is_signed()))`
    — `slt` / `sgt` on `i32x8`, `ult` / `ugt` on `u32x8`. The reading comes
    from the shape sema resolved on the call target, as `max` / `min` read it
    for `smax` / `umax`.
  - Float lanes: the **ordered** `fcmp olt` / `fcmp ogt`, carrying the
    function's fast-math flags like `Eq`. A NaN on either side answers false,
    so its mask lane is `0`: `f64x4.select(a.lt(b), a, b)` picks `b` on a NaN
    lane.
  - Both followed by `sext <lanes x i1>` to the integer-mask lane width.
  - Labels `LL_VEC_LT` / `LL_VEC_GT`.
- **No fused form.** The `EqMovemask` peephole matches `Eq` only; an ordered
  compare under `movemask` keeps the two-node form.
- **HIR**: `VectorOp::{Lt, Gt}` are declared after `Insert`. The enum is
  serialised positionally (bincode writes a variant index), so its declaration
  order is part of the serialised format.

Fixtures: `tests/samples/compile_pass/simd/vector_ordered_compare_vs_scalar_agree.axle`
(every lane against the scalar `<` / `>` on signed, unsigned and NaN lanes,
through `select` and `movemask`), `tests/samples/compile_fail/simd/vector_lt_static_form_rejected.axle`
(E0714), `vector_gt_shape_mismatch.axle` (E0716).

## `Movemask` — `v.movemask()`

Pack each lane's MSB into the low `lanes` bits of the shape's **mask word**
— an `i32` up to 32 lanes, an `i64` above (`VectorShape::mask_word_bits`,
which sema's result type and codegen's pack both read). Canonical
post-comparison reducer for SwissTable probing, and the 64-bit non-zero
bitmap of a JPEG block (`u8x64` / two `i16x32` compares).

- **Arity**: 0 (receiver only — `v.movemask()`).
- **Args**: the receiver `v : Vec<elem, lanes>`. **Integer lanes only**: a float-lane receiver is rejected in sema with **E0718** (`vector_op_requires_integer`) — codegen's MSB pack (`icmp slt v, 0`) has no float-lane sign-bit bitcast. No lane count is refused: the widest shape, `u8x64`, fills the `i64` word exactly, so E0727 is not used. Float-lane support is not built; see Limits / Uncabled.
- **Result**: `i32` for ≤ 32 lanes, `i64` for 64.
- **Sema**: `vector_builtins/mask.rs::build_movemask`, whose `check_movemask_shape` holds the lane rule; a refusal recovers with a node of the mask word's type. The integer-lanes-only restriction is enforced there, not through `VectorOp::requires_float()` (that predicate names only `Fma`, the one float-restricted op).
- **Codegen**: `vector_builtins/mask.rs::lower_movemask`:
  1. `icmp slt v, 0` → `<lanes x i1>` (bit set ⇔ lane MSB was set);
  2. `bitcast <lanes x i1>` → `i<lanes>` (via `Context::custom_width_int_type(NonZeroU32::new(lanes))`);
  3. `zext i<lanes>` → the mask word, skipped when `lanes` already is its
     width (`i32x…` never, `u8x64` → `i64` directly).
  - LLVM folds the chain to the host's native bit-mask instruction
    (`pmovmskb` for `i8x16`, NEON `vqmovn` / `vshrn` shapes, etc.).

## `EqMovemask` — no surface spelling

`a.eq(b).movemask()` fused into one node by
`hir_passes::numeric::peephole::vector::fold`. There is no method for it: sema
builds the `Eq` and the `Movemask` from the surface as usual, and the pass
rewrites the composition.

The pair round-trips through the lane width for nothing. `Eq` owes its
consumers a `-1 / 0` mask, so it `sext`s its `<lanes x i1>` up; `Movemask`
accepts any integer-lane vector, so it recovers a `<lanes x i1>` with
`icmp slt v, 0`. Against a comparison result both steps are the identity.

- **Args**: the `Eq`'s two operands. 
- **Result**: the `Movemask`'s mask word.
- **Integer lanes only.** A float `Eq` reports its mask in the
  bit-equivalent integer shape, so one node cannot carry both the compare
  shape and the pack shape; those pairs keep the two-node form.
- **Codegen**: `vector_builtins/mask.rs::lower_eq_movemask` — `icmp eq`
  then the shared `pack_lane_bits` (`bitcast` + `zext`). The pair never
  widens the compare to the mask shape and narrows it back, which is the cost
  that matters in a SwissTable probe loop.
- Reaching the surface dispatcher with this op is an invariant breach and
  surfaces `vector_op_has_no_method_form`, the same internal diagnostic
  `LiteralConstruct` uses.

## `Select` — `Tx<L>.select(mask, a, b)`

Masked blend: where the mask has a lane-bit set, output lane from `a`; otherwise from `b`.

- **Arity**: 3.
- **Args**:
  - `mask : Vec<int_lanewidth, lanes>` — sema computes the integer mask shape via `shape.integer_mask()` (`f32xN ↔ i32xN`, `f64xN ↔ i64xN`, integer-elem shapes mask to themselves) and rejects mismatches with **E0716** tagged `"select"`.
  - `a`, `b : Vec<elem, lanes>` — rejected with **E0716** tagged `"select (a)"` / `"select (b)"` for per-operand attribution.
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).
- **Sema**: `vector_builtins/blend.rs::build_select`.
- **Codegen**: `vector_builtins/blend.rs::lower_select`:
  1. `icmp ne <mask vector>, 0` → collapses the integer mask to `<lanes x i1>`;
  2. `select <Nxi1>, <NxT> a, <NxT> b` → blended `<NxT>`.
  - LLVM lowers to `blendv*` / `vpblendvb` on x86, masked moves on AVX-512, conditional select on NEON.

`Select` uses the **type-name receiver** form (`f64x4.select(…)`), keyed on the receiver *name* by `try_vector_method`. The value receiver is rejected with **E0714**.

## `Shuffle` — `v.shuffle(indices)`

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
    Reaching the second vector's lanes is `Permute`'s form, below.
- **Result**: `Vec<elem, lanes>` (= `shape.vec()`).
- **Sema**: `vector_builtins/shuffle.rs::build_shuffle` via `shape::check_shuffle_indices_arg`, which returns the folded lane values instead of a bare bool. The dispatcher re-wraps those values into a fresh `VectorBuiltin { shape: i32xL, op: LiteralConstruct }` node that replaces the raw source array before the call is built — the mask that reaches codegen is always a `VectorBuiltin` call, never the literal array HIR.
- **Codegen**: `vector_builtins/blend.rs::lower_shuffle`:
  - `shufflevector v, undef, <indices>`. LLVM requires the mask operand to be a **constant** `<lanes x i32>` vector. The materialised `LiteralConstruct` mask lowers through `splat::lower_literal_construct`, whose `insertelement` chain over literal operands folds to a genuine LLVM constant vector as it is built; a mask that still reaches codegen as anything `Value::as_vector` refuses is a sema↔codegen drift, rejected with the typed internal error `VECTOR_SHUFFLE_MASK_NOT_VECTOR`.

## `Permute` — `a.shuffle(b, indices)` / `v.shuffle(indices)` of another length

The general shuffle. Built by `vector_builtins/shuffle.rs::build_shuffle`
whenever the call is not the one-source, same-length permute above: a second
source vector, or an index count other than the receiver's lane count.
`VectorOp::Permute { lanes }` carries the **result** lane count, so the result
type `Vec<elem, lanes>` is a function of `(shape, op)` and codegen never reads
an argument type to learn it.

- **Arity**: 1 or 2 — `v.shuffle(indices)` or `a.shuffle(b, indices)`.
- **Args**: `b` has `a`'s exact shape (**E0716**). The indices are an inline
  `i32` array literal of any length (**E0716** otherwise); each folds to a
  constant below `lanes` for one source and below `2 × lanes` for two
  (**E0716** `vector_shuffle_index_out_of_range`). Index `i` picks `a[i]`
  below `lanes` and `b[i − lanes]` from there.
- **Result**: `Vec<elem, n>` for `n` indices, which must be a shape a program
  can name — 64, 128, 256 or 512 bits (`VectorShape::is_representable`,
  **E0716** `vector_shuffle_result_shape` otherwise). This is how a vector is
  split into halves (`v.shuffle([4, 5, 6, 7])`), two are joined
  (`a.shuffle(b, [0, …, 7])`), or lanes are interleaved
  (`a.shuffle(b, [0, 8, 1, 9, …])`, the unpack step of a transpose).
- **HIR args**: `[a, mask]` or `[a, b, mask]`, the mask the same materialised
  `LiteralConstruct` of `i32` lanes `Shuffle` uses, of the result's length.
- **Codegen**: `vector_builtins/blend.rs::lower_permute` —
  `shufflevector a, b, <mask>` (one source: `a`'s own `undef` as `b`, which the
  index bound never reaches). x86 selects `vpunpck*`, `vpermt2w` /
  `vpermi2w`, `vperm2i128` and friends, as `simd_isel_asm` holds.

Fixtures: `tests/samples/compile_pass/simd/shuffle_two_sources.axle`,
`tests/samples/compile_fail/simd/shuffle_result_not_a_vector.axle`,
`shuffle_two_sources_index_out_of_range.axle`.

## See also

- [`../vec-types.md`](../vec-types.md) — integer vs. float lane types and integer-mask computation

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `movemask` on float lanes | not built; sema refuses it with E0718 | a sign-bit bitcast to the integer-lane shape before the compare, in `vector_builtins/mask.rs::lower_movemask`, with the sema refusal in `check_movemask_shape` lifted for float lanes |
