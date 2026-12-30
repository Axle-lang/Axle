# SIMD vector types — `Vec<elem, lanes>`

**What.** The HIR type `Vec<elem, lanes>` and the lane shapes built from it (`f32x8`, `u8x16`, …).

**Why.** A vector's lane type and lane count decide which operations are legal and which instruction they become. Keeping the shape in one type lets sema, codegen and the runtime agree on it.

**How.** Sema parses a name such as `f32x8` into the type, and codegen maps it to an LLVM `<8 x float>`.

## HIR shape

```rust
pub enum HirType {
    // ...
    Vec { elem: Box<HirType>, lanes: u32 },
}
```

Lives in `axle_hir_core::ty::HirType`. The boxed inner `elem` is a numeric scalar (`I8`…`I64`, `U8`…`U64`, `F32`, `F64`) and carries the whole of the lane's identity, signedness included: `u8x16` holds `elem = U8` and `i8x16` holds `elem = I8`.

The operations that differ between them (`umax`/`smax`, `udiv`/`sdiv`, `lshr`/`ashr`) are selected from it through `HirType::scalar_signedness` — the same producer every scalar op reads, which answers a `Vec` by its lane.

A lane is one scalar in a fixed run of bits. `f32x8` is eight 32-bit lanes,
256 bits in all, laid out in memory order:

```text
f32x8 : 8 lanes x 32 bits = 256 bits

 ┌────────┬────────┬────────┬────────┬────────┬────────┬────────┬────────┐
 │ lane 0 │ lane 1 │ lane 2 │ lane 3 │ lane 4 │ lane 5 │ lane 6 │ lane 7 │
 │  f32   │  f32   │  f32   │  f32   │  f32   │  f32   │  f32   │  f32   │
 └────────┴────────┴────────┴────────┴────────┴────────┴────────┴────────┘
 ^ base                                                                ^ base + 32 bytes
```

Signedness lives in `elem` and nowhere else. A separate `signed: bool` beside
a bit-type `elem` would put one fact in two places, and two values could then
compare unequal while rendering identically. `parse_simd_vec_name` and the
shape constructor both produce `elem: U8` for `u8x16`, and
`test_parse_simd_vec_name_agrees_with_the_shape_constructor` holds them equal.

A lane argument is checked against the lane's exact type: `u32x4(…)` takes `u32`s. Building one from an `i32` needs a cast, which is the same refusal [E0037](../errors/codes/types-and-members.md) makes on scalars — a lossy projection from lane type to bit type is what would wave it through.

A bare integer literal in lane position adopts the lane type when it fits, so `u32x4(1, 2, 3, 4)` needs no casts. A lane computed in an `i32` must be cast first:

```axle
fn main() : i32 {
    let lanes : u32x4 = u32x4(1, 2, 3, 4);     // literals adopt the lane type
    let ones : u32 = -1 as u32;                // the all-ones bit pattern, written down
    let mixed : u32x4 = u32x4(ones, 1, 1, 1);
    return 0;
}
```

Samples:

- `tests/samples/compile_pass/simd/unsigned_lanes.axle` — the unsigned lane ops.
- `tests/samples/compile_fail/simd/vector_literal_lane_mismatch.axle` — E0717 on a short literal list.
- `tests/samples/compile_fail/simd/f32x8_is_a_reserved_name.axle` — E0003.

The numeric-elem restriction is enforced by [both recognisers](#parser-rule) and by `VectorShape::from_vec_type` at the dispatch boundary. The rest of the pipeline treats the `Vec` arm as a numeric lane type and a lane count, without re-checking.

## Lane elem + shape — `axle_hir_core::vector::VectorShape`

A pair of tiny `Copy + Eq + Hash` types accompany every SIMD op so
the enclosing `HirCallTarget::VectorBuiltin { shape, op }` stays
hash-friendly even though `HirType` is `PartialEq`-only.

```rust
pub enum VectorElem { I8, I16, I32, I64, U8, U16, U32, U64, F32, F64 }

pub struct VectorShape {
    pub elem:  VectorElem,
    pub lanes: u32,
}
```

`VectorElem` helpers used across sema / codegen / runtime:

| Method | Purpose |
|---|---|
| `bits()` | Lane width (`I8 → 8`, `F64 → 64`, …) |
| `name()` | User-facing source-level scalar name (`"i8"`, `"u8"`, `"f32"`, …) — sema diagnostics, and the prefix of `VectorShape::name` |
| `bit_tag()` | LLVM bit-type tag for intrinsic / runtime-symbol mangling (`llvm.fma.v8f32`, `llvm.vector.reduce.umax.v16i8`). Unsigned lanes mangle as their signed width (`u8 → "i8"`) — LLVM integer types are sign-agnostic |
| `is_signed()` | `false` for `u8` … `u64`; `true` for signed ints + floats. Picks `smax`/`umax`, `sdiv`/`udiv`, … |
| `is_float()` / `is_integer()` | Float vs integer lane predicate |
| `to_hir_type()` | The lane's scalar type, signedness included (`U8 → U8`) — what a lane argument is checked against |
| `from_hir_type(&HirType)` | Recover the lane kind from a scalar type |
| `int_range()` | `(min, max)` of an integer lane — the bounds `saturate` clamps to; `None` for a float lane |

`VectorShape` helpers:

| Method | Purpose |
|---|---|
| `new(elem, lanes)` | Const constructor |
| `vec()` | Build the matching `HirType::Vec { Box<elem.to_hir_type()>, lanes }` |
| `from_vec_type(&HirType)` | Inverse of `vec()` — recover the shape from a `Vec` type, reading its lane type |
| `name()` | `"f32x8"` / `"u8x16"` (composed from `elem.name()` + `lanes`) |
| `matches_vec(&HirType)` | `true` when the argument is exactly this shape (lane kind incl. signedness + lane count) — used by every sema validator |
| `integer_mask()` | The integer-lane shape paired with this value-lane shape (`f32xN ↔ i32xN`, `f64xN ↔ i64xN`; integer shapes, signed or unsigned, map to the signed int of the same width) — used by `select`'s and `storeCompressed`'s mask validators |
| `bits()` | Whole width, `lanes × lane bits` (`None` past `u32`) — what `reinterpret` keeps |
| `is_representable()` | `true` for a whole width of 64 / 128 / 256 / 512 bits — the shapes a program can name, which a shuffle's result must land on |
| `mask_word_is_wide()` | whether that word is the 64-bit one |
| `mask_word_bits()` | `32`, or `64` above 32 lanes — `movemask`'s result width, read by sema's result type and codegen's pack alike |
| `pair_sums()` | `dotPairs`' result shape: signed lanes twice as wide, half as many; `None` for a lane with no signed double |

## Parser rule

**A vector name is recognised on two roads**, and only one of them checks the total width.

```text
 `u8x16` written as a type            `f32x8::splat(…)` / `f32x8(…)`
            │                                     │
            ▼ parser                              ▼ sema, by name
 parse_simd_sugar                        parse_simd_vec_name
   lane count in {2,4,8,16,32,64}          lanes × lane bits in {64,128,256,512}
            │ AxleType::Simd                      │
            ▼ sema: types/resolve_ctx.rs          ▼
            └───────────► VectorElem + VectorShape ───► HirType::Vec
```

| | Type position | Value position (static call, constructor) |
|---|---|---|
| Recogniser | `parse_simd_sugar`, `crates/1-frontend/axle_parser/src/types.rs` | `parse_simd_vec_name`, `crates/2-sema/axle_sema_lowering/src/hir_builder/types/names.rs` |
| Split | on the first `x` | on the rightmost `x` |
| Scalar | `i8`…`i64`, `u8`…`u64`, `f32`, `f64` | the same ten |
| Lane count | one of `limits::SIMD_SURFACE_LANE_COUNTS` | non-zero `u32` |
| Total width | **not checked** | 64, 128, 256 or 512 bits |

A name a recogniser does not take falls through to ordinary name resolution: `a : f32x3` is **E0014** (undefined type).

Because the type road has no width gate, `a : f32x32` and `a : i8x2` are accepted as types, while `f32x32::splat(1.0)` is refused.

`test_parse_simd_vec_name_agrees_with_the_shape_constructor` in `names.rs` holds the two constructions of a lane type equal.

The shapes `parse_simd_vec_name` accepts:

| Total | f32 | f64 | i8 | i16 | i32 | i64 |
|---|---|---|---|---|---|---|
| 64 bits | `f32x2` | — | `i8x8` | `i16x4` | `i32x2` | — |
| 128 bits | `f32x4` | `f64x2` | `i8x16` | `i16x8` | `i32x4` | `i64x2` |
| 256 bits | `f32x8` | `f64x4` | `i8x32` | `i16x16` | `i32x8` | `i64x4` |
| 512 bits | `f32x16` | `f64x8` | `i8x64` | `i16x32` | `i32x16` | `i64x8` |

Each integer shape has an unsigned twin at the same widths (`u8x16`,
`u16x8`, `u32x4`, `u64x2`, …) — same LLVM vector type, differing only
in the op the lane signedness selects (`umax`/`smax`, `udiv`/`sdiv`).

No table of register widths is stored in code. Codegen materialises whichever shape sema accepted, and LLVM legalises a width the target lacks (a split pair of registers, for instance).

## Codegen — `<lanes x elem>` materialisation

Codegen never builds vector LLVM types ad-hoc. Every site goes through
`HirTypeMapper::map(&HirType::Vec)`. Its `vector_type` refuses a lane element
that is not a numeric scalar (a `bool` included, though LLVM holds it as `i1`)
with the internal error `vec_non_scalar_elem`, before mapping it.

The kernel's `Types::vector(element, lanes)` then answers `None` for an
aggregate, which LLVM has no vector of. The `vector_builtins::vec_llvm_ty`
helper routes through the mapper for the lowerers that use it, and turns a
non-vector result into the internal error `VECTOR_BUILTIN_BAD_LANE_TYPE`.

## Pretty-printing

- Sema `pretty_type` renders `Vec { f32, 8 }` as `"f32x8"`.
- The LSP's `render::render_type` delegates straight to that `pretty_type`,
  so hover over a `let v : f32x8 = …` binding shows `f32x8`, not
  `Vec<f32, 8>` — one spelling, not two that can drift.

## Errors

The refusals:

| Case | Refusal |
|---|---|
| a lane type that is not a numeric primitive (a defensive check: the parser names numeric lanes only) | **E0001** (`SemanticError::simd_lane_not_numeric`) |
| a user `fn` named like a lane constructor `parse_simd_vec_name` accepts | **E0003** |
| a shape mismatch between operands | **E0001**: `vector_operand_mismatch` for arithmetic, `vector_bitwise_shape_mismatch` for `&`, `\|`, `^` and the shifts |
| a method-dispatch failure | the **E0714-E0718** family, see the error codes section of [`builtins.md`](builtins.md) |

## See also

- [`builtins.md`](builtins.md) — the operations on `Vec<elem, lanes>`
- [`vector-arith.md`](vector-arith.md) — `a + b` shape rules
- [`target-features.md`](target-features.md) — which lane widths the host can execute

## The alignment of an indexed `load` / `store`

Every access to a lane — indexed or not — is capped at the 16 bytes allocated
storage guarantees, whatever the lane's width asks for; see
[`../memory/tiers/overview.md`](../memory/tiers/overview.md#alignment). What
follows is the narrower question below that ceiling.

A `Tx<L>::load(buf, i)` carries the alignment of the **element**, not of the
vector: the index is free, so the address is `base + i·sizeof(elem)` and the
only guaranteed alignment is `gcd(align(base), sizeof(elem))`. For `f64x8` that
is `align 8`.

`align 64` — the real alignment when the index is a multiple of the lane count
(`f64x8::load(buf, c * 8)`, and the one
`auto_vectorize` produces by construction) — would need:

- an `index_divisibility` analysis: a congruence lattice
  `⊤ / MultipleOf(NonZeroU32) / ⊥`, join = gcd, over the index of a
  `VectorBuiltin{Load|Store}`. Two producers: the hand-written `c * 8` (a
  `Mul(local, IntLiteral)`, provable in one match) and
  `hir_passes::loops::auto_vectorize`, which knows its own stride and can stamp
  `MultipleOf(lanes)` as it rewrites the loop;
- the field in `CallSiteFacts` (`expr/calls/call_effect.rs`) — the boxed group of
  **per-site** facts — and not on `HirCallTarget::VectorBuiltin`, which
  describes the target;
- on the codegen side, `align = min(elem_align · witness, lanes · sizeof(elem))`.

**It is not done.** On the x86 targets Axle supports, the aligned and the unaligned
form of the vector move cost the same when the address is aligned, so the gain
would be small. The cost is a new analysis, a new HIR field and a soundness
obligation whose failure is a memory fault rather than a slowdown. See Limits / Uncabled.

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| Total-width gate on a vector **type** annotation (`f32x32`, `i8x2`) | not applied; only the value-position recogniser checks it | the `AxleType::Simd` arm of `types/resolve_ctx.rs`, through `VectorShape::is_representable` |
| `align 64` on a vector `load` or `store` whose index is a multiple of the lane count | not built; the access carries the element alignment | an `index_divisibility` congruence analysis (`MultipleOf` joined by gcd) over the index of a `VectorBuiltin` `Load` or `Store`, stamped by sema, with the codegen alignment `min(elem_align · witness, lanes · sizeof(elem))` |
| The per-site field that would carry that congruence | not built | `CallSiteFacts` in `expr/calls/call_effect.rs`, not `HirCallTarget::VectorBuiltin` |
