# Lane conversions

**What.** The three operations that change the lane type of a vector: `Convert` (widen or narrow), `Saturate` (narrow with clamping) and `Reinterpret` (same bits, another type).

**Why.** Integer and float kernels move between lane types constantly, and each move must state its sign and its overflow behaviour exactly.

**How.** Each operation rests on one width relation. Sema refuses the others, and codegen emits `sext`, `zext`, `trunc`, `sitofp` / `uitofp`, `fpext` / `fptrunc`, a saturating `fptosi.sat` / `fptoui.sat`, a clamp or a `bitcast`.

They are the widen / narrow / pack steps every integer kernel is built from —
bytes widened to 16-bit lanes before a multiply, 32-bit sums packed back to 16
bits, a signed vector read as unsigned for an unsigned multiply.

| Op | Surface | Lowers to | x86 selects |
|---|---|---|---|
| `Convert` | `T::convert(v)` | integer lanes: `sext` / `zext` / `trunc`, or nothing at an equal width; with float lanes: the scalar `as` (table below) | `vpmovzx*` / `vpmovsx*`, `vpmov*` truncations, `cvtdq2ps`, `cvttps2dq` plus its clamp, `cvtps2pd` / `cvtpd2ps` |
| `Saturate` | `T::saturate(v)` | `llvm.smax` + `llvm.smin` (signed source) or `llvm.umin` (unsigned), then `trunc` | `vpackssdw` / `vpackuswb` (AVX2), `vpmovsdw` / `vpmovusdw` (AVX-512) |
| `Reinterpret` | `T::reinterpret(v)` | `bitcast` | no instruction |

## The shape rule

All three are **type-name forms**: the receiver names the destination shape
and the argument is the vector converted — `i16x32::convert(bytes)`, like
`splat` and `load`. The instance spelling `v.convert()` is **E0714**
(`vector_op_needs_type_receiver`); `vector_builtins/instance.rs::dispatch_vec_instance`
refuses the three names before looking them up.

Sema builds them in `vector_builtins/convert.rs::build_conversion`, reached
from the type-name dispatcher before the op-name lookup.

The HIR call is built on the **operand** shape, the destination riding on the
op — `Convert { to: VectorElem }`, `Saturate { to: VectorElem }`,
`Reinterpret { to: VectorShape }`. The result type is then a function of
`(shape, op)` (`VectorOp::result_type`), and codegen reads the
source signedness off `shape` without re-reading an argument's type.

Each conversion rests on one width relation and refuses the others
(`vector_builtins/convert.rs::admissible`):

| Op | Keeps | Refuses |
|---|---|---|
| `convert` | the lane count | another lane count (**E0716** `vector_convert_lane_count`) |
| `saturate` | the lane count, and narrows | a float lane on either side (**E0718** `vector_lane_op_requires_integer`), a lane no narrower than the source's (**E0716** `vector_saturate_not_narrowing`), plus `convert`'s refusal |
| `reinterpret` | every bit | another whole width (**E0716** `vector_reinterpret_width`) |

A non-vector argument is **E0716** (`vector_method_arg_type`, "a vector"), a
missing or extra one **E0715**.

## `Convert` — `T::convert(v)`

Each lane to `T`'s lane type, lane count kept.

- A **wider** lane extends by the **source's** signedness: `i32x8::convert` of
  an `i16x8` holding `-3` answers `-3`; `u16x8::convert` of a `u8x8` holding
  `255` answers `255`. `u32x8::convert(i16x8)` sign-extends too — the source
  decides, the destination only names the width.
- A **narrower** lane keeps the low bits (`300` → `44` in an `i8`).
- An **equal** width reads the same bits under the other signedness.

Between a float and an integer lane, and between `f32` and `f64`, each lane
converts as the scalar `as` does:

| From → to | Each lane | Lowering |
|---|---|---|
| integer → float | rounded to nearest (`2^24 + 1` is no `f32`) | `sitofp` / `uitofp` by the source's signedness (kernel `lanes_int_to_float`) |
| float → integer | toward zero, clamped to the range, `NaN` → `0`, a negative value into an unsigned lane → `0` | `llvm.fptosi.sat` / `fptoui.sat` by the **target's** signedness |
| `f32` ↔ `f64` | widened exactly, narrowed to nearest | `fpext` / `fptrunc` (kernel `lanes_float_resize`) |

Codegen (`vector_builtins/lanes/convert.rs::lower_convert`): picks the row
by the two lane kinds; between integer lanes, `sext` / `zext` / `trunc`, or
nothing at an equal width.

## `Saturate` — `T::saturate(v)`

Each lane to the narrower `T`, clamped to `T`'s range instead of wrapped —
`i8x8::saturate` of `300` is `127`, `u8x8::saturate` of `-3` is `0`.

Codegen (`lower_saturate`): the bounds of `T`
(`VectorElem::int_range`) splatted in the **source** width — a narrower lane's
bounds always fit a wider one — then `llvm.smax` + `llvm.smin` for a signed
source (both sides clamp) or `llvm.umin` alone for an unsigned one (its floor is
already `0`), then `trunc`. That is the shape x86 selects as a saturating pack.

## `Reinterpret` — `T::reinterpret(v)`

The same bits typed as `T`, whose whole width equals `v`'s — any lane kinds,
floats included, and any lane counts (`u8x16::reinterpret(i16x8)`). Codegen
(`lower_reinterpret`): `bitcast`. On a little-endian target lane 0 of the
result holds the low bits of lane 0 of the source.

## Fixtures

- `tests/samples/compile_pass/simd/lane_conversions.axle` — every integer rule
  above, lane by lane.
- `tests/samples/compile_pass/simd/vector_convert_int_float_vs_scalar_agree.axle`
  — the float rows against the scalar `as`: NaN, a clamp on either side, a
  negative value into `u32`, an integer no `f32` holds, `0.1` narrowed.
- `tests/samples/compile_fail/simd/{convert_lane_count_mismatch,
  saturate_not_narrowing, reinterpret_width_mismatch, saturate_float_lanes,
  convert_on_a_value}.axle`.
- `crates/6-tools/axle_cli/tests/integration/simd_isel_asm.rs` — the pack and
  widen instructions, per CPU level.

## See also

- [`lanewise.md`](lanewise.md) — the arithmetic these conversions feed
- [`compare-and-mask.md`](compare-and-mask.md) — `shuffle`, which splits and
  joins vectors when a conversion needs another lane count

## Limits / Uncabled

| item | state | where it would plug in |
|---|---|---|
| A conversion that changes the lane count and the lane type in one op (`i32x8::convert(i16x16)`) | not built, by design: `convert` keeps the lane count, so the width change is one `shuffle` plus one `convert` | `vector_builtins/convert.rs::admissible` would admit a second lane-count rule only with its own `Conversion` variant |
