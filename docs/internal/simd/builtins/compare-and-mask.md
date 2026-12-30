# Comparison, masking, and permutation

**What.** The operations that compare two vectors lane by lane, pack the comparison into a bit mask, blend two vectors by a mask, and rearrange lanes: `Eq`, `Lt`, `Gt`, `Movemask`, `EqMovemask`, `Select`, `Shuffle` and its general form `Permute`.

**Why.** Comparisons produce masks, and masks drive blends and bit packs. Keeping the mask shape, the blend and the permutation in one page makes the flow from comparison to result easy to follow.

**How.** A comparison answers an integer mask, with `-1` where the relation holds. `Select` and `Movemask` consume that mask. `Shuffle` and `Permute` take constant lane indices.

```text
a.lt(b) ──► icmp / fcmp ──► <lanes x i1> ──► sext ──► integer mask (-1 / 0)
                                                       ├──► Tx<L>::select(mask, a, b)  lane blend
                                                       └──► mask.movemask()            mask word

a.eq(b).movemask() ──► EqMovemask: icmp eq, pack directly (no sext, no widen)
```

| Op | Surface | Receiver | Extra args | Result |
|---|---|---|---|---|
| `Eq` / `Lt` / `Gt` | `a.eq(b)` / `a.lt(b)` / `a.gt(b)` | instance | one vector of `a`'s exact shape | integer-mask shape |
| `Movemask` | `v.movemask()` | instance | none | `i32` (up to 32 lanes), `i64` above |
| `EqMovemask` | none: fused from `Eq` + `Movemask` | n/a | n/a | the mask word |
| `Select` | `Tx<L>::select(mask, a, b)` | type name | mask, `a`, `b` | `Vec<elem, L>` |
| `Shuffle` | `v.shuffle(indices)` | instance | constant `i32` literal of `L` entries | `Vec<elem, L>` |
| `Permute` | `a.shuffle(b, indices)` / `v.shuffle(indices)` of another length | instance | optional second vector, constant `i32` literal | `Vec<elem, n>` |

A wrong argument count is **E0715**; the wrong receiver form is **E0714**
(`vector_op_needs_instance_receiver` / `vector_op_needs_type_receiver`). The
integer-mask shape of a vector shape is `shape.integer_mask()`: `f32xN` →
`i32xN`, `f64xN` → `i64xN`, every integer shape its own signed width.

## `Eq` — `a.eq(b)`

Lane-wise equality. The result is the **integer-mask** shape; sema stamps that
shape on the call type and codegen emits the matching `sext`, so the two crates
agree.

- **Args**: each `Vec<elem, lanes>`.
- **Sema**: `vector_builtins/instance.rs::build_compare` (`check_vec_operands`);
  result type from `VectorOp::result_type`.
- **Codegen**: `vector_builtins/comparison/cmp.rs::lower_compare`:
  - float lanes: `fcmp oeq` (**o**rdered — both operands non-NaN) → `<N x i1>`;
  - integer lanes: `icmp eq` → `<N x i1>`;
  - then `sext <N x i1>` to the integer-mask lane width. A float shape lands in
    the bit-equivalent integer vector, since `sext` into a float vector is
    illegal IR; an integer shape's mask equals the operand shape. Matching
    lanes hold `-1` (all bits set), the others `0`.

The `-1 / 0` mask is deliberate: it feeds `select` and `Movemask` without a
bitcast. When the consumer *is* a `Movemask`, the pair fuses into `EqMovemask`.

## `Lt` / `Gt` — `a.lt(b)` / `a.gt(b)`

Lane-wise `<` and `>`, with `Eq`'s result: `-1` where the relation holds and
`0` elsewhere, so the result feeds `select` and `movemask` directly.

- **Args**: each `Vec<elem, lanes>` of the receiver's exact shape, signedness
  included — `a.gt(b)` with `a : i32x8` and `b : u32x8` is **E0716**, because the two lane types order
  the same bits differently. The type-name spelling `i32x4::lt(a, b)` is
  **E0714**.
- **Sema**: `vector_builtins/instance.rs::build_compare`, in the same arm as
  `Eq`.
- **Codegen**: `vector_builtins/comparison/cmp.rs::lower_compare` with
  `LaneRelation::{Less, Greater}`, the lowering `Eq` shares:
  - integer lanes: `icmp` ordered by the lane's own signedness,
    `IntCmp::ordered(OrderRel::{Lt, Gt}, Signedness::from_signed(shape.elem.is_signed()))`
    — `slt` / `sgt` on `i32x8`, `ult` / `ugt` on `u32x8`. The reading comes
    from the shape sema resolved on the call target, as `max` / `min` read it
    for `smax` / `umax`;
  - float lanes: the **ordered** `fcmp olt` / `fcmp ogt`, carrying the
    function's fast-math flags as `Eq` does. A NaN on either side answers
    false, so its mask lane is `0`: `f64x4::select(a.lt(b), a, b)` picks `b` on
    a NaN lane;
  - then `sext` to the integer-mask lane width. Labels `LL_VEC_LT` /
    `LL_VEC_GT`.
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

Packs each lane's MSB into the low `lanes` bits of the shape's **mask word** —
an `i32` up to 32 lanes, an `i64` above (`VectorShape::mask_word_bits`, which
sema's result type and codegen's pack both read). It is the canonical
post-comparison reducer for SwissTable probing and for the 64-bit non-zero
bitmap of a JPEG block (`u8x64` / two `i16x32` compares).

- **Args**: the receiver alone. **Integer lanes only**: a float-lane receiver is
  **E0718** (`vector_op_requires_integer`), because codegen's MSB pack
  (`icmp slt v, 0`) has no float sign-bit bitcast. No lane count is refused:
  the widest shape, `u8x64`, fills the `i64` word exactly. Float-lane support is not built; see Limits / Uncabled.
- **Sema**: `vector_builtins/mask.rs::build_movemask`, whose
  `check_movemask_shape` holds the lane rule; a refusal recovers with a node of
  the mask word's type. The restriction is enforced there, not through
  `VectorOp::requires_float()`, which names the float-only ops: `Fma` and the
  rounding family.
- **Codegen**: `vector_builtins/comparison/mask.rs::lower_movemask`, then the shared
  `pack_lane_bits`:
  1. `icmp slt v, 0` → `<lanes x i1>` (bit set ⇔ lane MSB set);
  2. `bitcast <lanes x i1>` → `i<lanes>`;
  3. `zext` to the mask word, skipped when `lanes` already is its width
     (`u8x64` goes to `i64` directly).
- LLVM folds the chain to the host's native bit-mask instruction (`pmovmskb`
  for `i8x16`, NEON `vqmovn` / `vshrn` shapes, …).

## `EqMovemask` — no surface spelling

`a.eq(b).movemask()` is fused into one node by
`hir_passes::numeric::peephole::vector::fold`. No method names it: sema builds
the `Eq` and the `Movemask` from the surface as usual, and the pass rewrites
the composition.

The pair round-trips through the lane width for nothing. `Eq` owes its
consumers a `-1 / 0` mask, so it `sext`s its `<lanes x i1>` up; `Movemask`
accepts any integer-lane vector, so it recovers a `<lanes x i1>` with
`icmp slt v, 0`. Against a comparison result both steps are the identity.

- **Args**: the `Eq`'s two operands. **Result**: the `Movemask`'s mask word.
- **Integer lanes only.** A float `Eq` reports its mask in the bit-equivalent
  integer shape, so one node cannot carry both the compare shape and the pack
  shape; those pairs keep the two-node form.
- **Codegen**: `vector_builtins/comparison/mask.rs::lower_eq_movemask` — `icmp eq` then
  the shared `pack_lane_bits`. The pair never widens the compare to the mask
  shape and narrows it back, which is the cost that matters in a SwissTable
  probe loop.
- Reaching the surface dispatcher with this op is an invariant breach and
  surfaces `vector_op_has_no_method_form`, the diagnostic `LiteralConstruct`
  also uses.

## `Select` — `Tx<L>::select(mask, a, b)`

Masked blend: where a mask lane is non-zero the output lane comes from `a`,
otherwise from `b`.

- **Args**:
  - `mask : Vec<int_lanewidth, lanes>` — the integer-mask shape; a mismatch is
    **E0716** tagged `"select"`;
  - `a`, `b : Vec<elem, lanes>` — **E0716** tagged `"select (a)"` /
    `"select (b)"` for per-operand attribution.
- **Sema**: `vector_builtins/blend.rs::build_select`.
- **Codegen**: `vector_builtins/lanes/blend.rs::lower_select`:
  1. `icmp ne <mask>, 0` → collapses the integer mask to `<lanes x i1>`;
  2. `select <N x i1>, <N x T> a, <N x T> b`.
- LLVM lowers to `blendv*` / `vpblendvb` on x86, masked moves on AVX-512,
  conditional select on NEON.

`Select` keeps the **type-name receiver** (`f64x4::select(…)`) because its
conceptual receiver is the mask, whose shape is not the value's. It is routed
by `try_vector_method`; a value receiver is **E0714**.

## `Shuffle` — `v.shuffle(indices)`

Permutes the lanes of `v` by a compile-time `i32[lanes]` index array.

- **Args**: `indices` is an inline literal (`v.shuffle([0, 1, 3, 2])`).
  `check_shuffle_indices_arg` (called with the receiver's lane count, or twice
  it when a second source is present) requires:
  1. a static `i32[N]` array literal — any other expression shape (a variable,
     a field access, a call) is **E0716** (`vector_shuffle_index_not_const`),
     since proving a `let`-bound array constant would need sema to track
     invalidation on reassignment, which it does not for arrays;
  2. each element const-folds through `int_eval::try_eval` — otherwise the same
     **E0716**;
  3. each value lies in `[0, bound)` — otherwise **E0716**
     (`vector_shuffle_index_out_of_range`). A `Shuffle` takes one source, so
     the bound is its own lane count: `lower_shuffle` emits
     `shufflevector(v, poison, mask)`, and an index in `[lanes, 2·lanes)` would
     select the `poison` operand and poison that lane. Reaching a second
     vector's lanes is `Permute`.
- **Sema**: `vector_builtins/shuffle.rs::build_shuffle`. The folded values come
  back from `check_shuffle_indices_arg`, and `build_shuffle` re-wraps them into
  a fresh `VectorBuiltin { shape: i32xL, op: LiteralConstruct }` that replaces
  the source array before the call is built. The mask that reaches codegen is
  always a `VectorBuiltin` call, never the literal array HIR.
- **Codegen**: `vector_builtins/lanes/blend.rs::lower_shuffle` —
  `shufflevector v, poison, <indices>`. LLVM requires a **constant**
  `<lanes x i32>` mask. The `LiteralConstruct` mask lowers through
  `splat::lower_literal_construct`, whose `insertelement` chain over literal
  operands folds to a constant vector as it is built. A mask that reaches
  codegen as anything `Value::as_vector` refuses is sema/codegen drift,
  rejected with the typed internal error `VECTOR_SHUFFLE_MASK_NOT_VECTOR`.

## `Permute` — `a.shuffle(b, indices)` / `v.shuffle(indices)` of another length

The general shuffle. `build_shuffle` builds it whenever the call is not the
one-source, same-length permute above: a second source vector, or an index
count other than the receiver's lane count. `VectorOp::Permute { lanes }`
carries the **result** lane count, so the result type `Vec<elem, lanes>` is a
function of `(shape, op)` and codegen never reads an argument type to learn it.

- **Args**: one or two operands before the indices — `v.shuffle(indices)` or
  `a.shuffle(b, indices)`. `b` has `a`'s exact shape (**E0716**). The indices
  are an inline `i32` array literal of any length (**E0716** otherwise); each
  folds to a constant below `lanes` for one source and below `2 × lanes` for
  two (**E0716** `vector_shuffle_index_out_of_range`). Index `i` picks `a[i]`
  below `lanes` and `b[i − lanes]` from there.
- **Result**: `Vec<elem, n>` for `n` indices, which must be a shape a program
  can name — 64, 128, 256 or 512 bits (`VectorShape::is_representable`,
  **E0716** `vector_shuffle_result_shape` otherwise). This splits a vector into
  halves (`v.shuffle([4, 5, 6, 7])`), joins two (`a.shuffle(b, [0, …, 7])`), or
  interleaves lanes (`a.shuffle(b, [0, 8, 1, 9, …])`, the unpack step of a
  transpose).
- **HIR args**: `[a, mask]` or `[a, b, mask]`, the mask the same materialised
  `LiteralConstruct` of `i32` lanes `Shuffle` uses, of the result's length.
- **Codegen**: `vector_builtins/lanes/blend.rs::lower_permute` —
  `shufflevector a, b, <mask>` (one source: `a`'s own `poison` as `b`, which the
  index bound never reaches). x86 selects `vpunpck*`, `vpermt2w` / `vpermi2w`,
  `vperm2i128` and friends, as `simd_isel_asm` holds.

Fixtures: `tests/samples/compile_pass/simd/shuffle_two_sources.axle`,
`tests/samples/compile_fail/simd/shuffle_result_not_a_vector.axle`,
`shuffle_two_sources_index_out_of_range.axle`.

## See also

- [`../vec-types.md`](../vec-types.md) — integer vs. float lane types and integer-mask computation

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| `movemask` on float lanes | not built; sema refuses it with E0718 | a sign-bit bitcast to the integer-lane shape before the compare, in `vector_builtins/comparison/mask.rs::lower_movemask`, with the sema refusal in `check_movemask_shape` lifted for float lanes |
