# `T::from(x)`, `T::clamp(x)`, `char::from(n)` — conversions that neither trap nor wrap

**What.** The three written conversions that answer a value the target cannot hold without aborting: `T::from(x)` builds `T | null`, `T::clamp(x)` saturates, and `char::from(n)` builds `char | null`.

**Why.** The trapping spelling is a control-flow shape (`narrow-checked.md`). These are not: the answer for every operand is a value, so the lowering is straight-line compares and `select`s and splits no block. That keeps them cheap enough to sit in a hot loop and leaves nothing for the optimiser to hoist around a trap.

**How.** Sema stamps the `CastKind` (`FallibleIntNarrowing`, `SaturatingIntNarrowing`, `FallibleFloatToInt`, `FallibleCodepoint`) and the `narrowing_fit` stamp; `expr/narrow_convert.rs` reads both. The nullable pair is built through `types/nullable.rs::present_when`, the door that takes a run-time flag where `lift_into_slot` takes the constant `true`.

## In the code

Files are under `crates/3-codegen/axle_codegen_lowering/src/`.

| Step | File | Entry point |
|---|---|---|
| `T::from` on an integer | `expr/narrow_convert.rs` | `fallible_int_narrow` |
| `T::clamp` | `expr/narrow_convert.rs` | `saturating_int_narrow` |
| `char::from` | `expr/narrow_convert.rs` | `fallible_codepoint` |
| `T::from` on a float | `expr/narrow_convert.rs` | `fallible_float_to_int` |

## Every `CastKind` `casts.rs` routes

This table is the whole `Cast` dispatch. The four conversion kinds are detailed below.

| `CastKind` | Emission |
|---|---|
| `IntWidening` | resize to the target width by the stamped signedness |
| `IntTruncation` | resize; `trunc nsw` when `narrowing_fit` is `SignedValue` and the source is wider |
| `CheckedIntNarrowing` | guard and trap ([`narrow-checked.md`](narrow-checked.md)) |
| `FallibleIntNarrowing`, `SaturatingIntNarrowing`, `FallibleFloatToInt`, `FallibleCodepoint` | below |
| `IntToFloat` | `sitofp` or `uitofp` |
| `FloatToInt` | `llvm.fptosi.sat` or `llvm.fptoui.sat` |
| `FloatWidening`, `FloatTruncation` | `fpext`, `fptrunc` |
| `Reinterpret` | `bitcast`, `ptrtoint`, `inttoptr`, or nothing between pointers |
| `PtrToFn`, `Upcast`, `SharedPayload` | the value unchanged |
| `SharedArrayPayload` | step past the array header |
| `EnumToInt` | read the tag, then resize |
| `NullableWrap`, `NullableUnwrap` | build or read the `{ present, value }` pair |
| `Downcast` | refused with `Unsupported` |

## What each kind emits

| Kind | Source | Value | Flag / clamp |
|---|---|---|---|
| `FallibleIntNarrowing` | integer | the operand resized to the target width, read as the source reads it | `not (below or above)`, one compare per bound the source can miss; the constant `true` when it cannot miss either |
| `SaturatingIntNarrowing` | integer | the operand resized, then `select`ed to the floor when below and to the ceiling when above | none |
| `FallibleFloatToInt` | `f32` / `f64` | the saturating float→int conversion | the float is in `[floor, past-ceiling)` and converts back to itself |
| `FallibleCodepoint` | integer | the operand as a 32-bit word | the operand, read at 64 bits, is at most `0x10FFFF` and outside the surrogate block |

The integer compares run in the **source's** width and reading against the target's bounds, as the trapping guard does: a negative `i32` is below a `u8`'s zero, which an unsigned compare would miss. A bound no source value can reach has no compare, so `i8::from(u8)` pays for the ceiling only.

The float test runs at double precision. The target's floor and the first value past its ceiling are both exact there (the second is a power of two), so the window test is exact, and a NaN fails both ordered compares.

The round trip (`float → integer → float == float`) rejects a fraction; it needs the window test first, because the saturating conversion would otherwise turn `2^63` into the largest `i64`, which reads back as `2^63`.

## The fit stamp

An operand the interval analysis shows inside the target's window leaves nothing to test. The window question is `axle_interval`'s `value_verdict` (`arith_fit.rs`), the same engine `narrowing_fit` and `narrowChecked` ask.

When the stamp is `NarrowingFit::SignedValue`, `from` carries the constant `true` and `clamp` is the plain resize; the **type** of the node is unchanged either way, so `from` stays `T | null` and no program changes meaning when a proof appears.

## Reading the code

| Question | Where |
|---|---|
| Which compares does this pair need? | `expr/narrow_convert.rs`, `bound_misses` |
| How is `{ present, value }` built from a run-time flag? | `types/nullable.rs`, `present_when` |
| Which labels name the compares? | `labels/conversions.rs` |
| Who decides the kind and the stamp? | `hir_builder/expr/primitive_members/convert.rs` |

## See also

- [`narrow-checked.md`](narrow-checked.md) — the trapping conversion, `T::exact`
- [`../../language/types.md`](../../language/types.md#numeric-conversions-as) — the surface rules

## Limits / Uncabled

| Item | State | Where it would plug in |
|---|---|---|
| `CastKind::Downcast` | refused: no RTTI check is emitted | `expr/casts.rs` |

Guard: the tests of `expr/narrow_convert.rs` and `expr/casts.rs`.
