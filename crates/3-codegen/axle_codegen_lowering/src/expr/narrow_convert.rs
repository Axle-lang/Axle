//! `T::from(x)` and `T::clamp(x)`: the conversions that meet a value the target
//! cannot hold without trapping and without wrapping.
//!
//! `from` answers `T | null` (`null` when the value does not fit), `clamp`
//! answers the target's own floor or ceiling for a value past it. Both are
//! straight-line code — compares and `select`s over the **source's** width and
//! reading, against the target's bounds — so no block is split and no trap is
//! declared; the trapping spelling is [`super::narrow_guard`].
//!
//! Two sources are not integers: a float source (`fallible_float_to_int`) is
//! `null` for a NaN, an infinity, a fraction or a value outside the target, and
//! `char::from(n)` (`fallible_codepoint`) is `null` for a number that is no
//! Unicode scalar value.
//!
//! Whether the test is wanted is the sema stamp: an operand proven inside the
//! target's window leaves nothing to test, and the stamp downgrades the node to
//! the plain conversion. Which bounds a source *can* miss is arithmetic over two
//! integer kinds, answered here from the two types.

use axle_common::{IntBits, IntKind};
use axle_hir_core::ty::{HirType, ScalarSignedness};
use axle_hir_core::verdict::NarrowingFit;

use axle_hir::expr::HirCastExpr;

use axle_codegen_llvm_kernel::compare::{FloatCmp, IntCmp, OrderRel, Signedness};
use axle_codegen_llvm_kernel::downcast;
use axle_codegen_llvm_kernel::ir::{Cond, Int, Value};
use axle_codegen_llvm_kernel::types::{FloatBits, Repr};

use super::casts::{float_to_int, Conversion};
use super::ProgramCodegen;
use crate::error::{internal_err, msg, CodegenError};
use crate::labels;
use crate::nullable;

/// The two integer kinds of a narrowing: what the operand is and what it becomes.
#[derive(Clone, Copy)]
struct IntKinds {
    source: IntKind,
    target: IntKind,
}

impl IntKinds {
    /// The kinds of an integer-to-integer cast, the target read through a
    /// nullable wrapper when the cast yields `T | null`.
    fn of(c: &HirCastExpr) -> Result<Self, CodegenError> {
        match (c.expr.ty.int_kind(), c.to.peel_nullable().int_kind()) {
            (Some(source), Some(target)) => Ok(Self { source, target }),
            (None, _) | (_, None) => Err(internal_err(msg::CONVERSION_CAST_NOT_NUMERIC)),
        }
    }

    /// How the operand's bits are read.
    fn reading(self) -> Signedness {
        Signedness::from_signed(self.source.is_signed())
    }
}

/// Which bound of the target a value of the source type can miss, as a compare
/// each. A bound no source value can reach has no compare at all.
struct BoundMisses<'ctx> {
    below: Option<Cond<'ctx>>,
    above: Option<Cond<'ctx>>,
}

/// The compares of `value` against the target's floor and ceiling.
fn bound_misses<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: Int<'ctx>,
    kinds: IntKinds,
) -> Result<BoundMisses<'ctx>, CodegenError> {
    let below = match kinds.target.min() > kinds.source.min() {
        true => Some(compare_with_bound(
            cg,
            value,
            kinds,
            OrderRel::Lt,
            kinds.target.min(),
        )?),
        false => None,
    };
    let above = match kinds.target.max() < kinds.source.max() {
        true => Some(compare_with_bound(
            cg,
            value,
            kinds,
            OrderRel::Gt,
            kinds.target.max(),
        )?),
        false => None,
    };
    Ok(BoundMisses { below, above })
}

/// `value <rel> bound`, the bound written at the source's own width. Called only
/// for a bound strictly inside the source window (`bound_misses`), so the
/// constant is exact at the source width.
fn compare_with_bound<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: Int<'ctx>,
    kinds: IntKinds,
    rel: OrderRel,
    bound: i128,
) -> Result<Cond<'ctx>, CodegenError> {
    let label = match rel {
        OrderRel::Lt | OrderRel::Le => labels::LL_CONVERT_BELOW,
        OrderRel::Gt | OrderRel::Ge => labels::LL_CONVERT_ABOVE,
    };
    let bound = cg.ir().const_of_kind(kinds.source, bound);
    Ok(cg
        .ir()
        .int_compare(IntCmp::ordered(rel, kinds.reading()), value, bound, label)?)
}

/// The operand at the target's width: a truncation, or an extension read as the
/// source reads it.
fn at_target_width<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: Int<'ctx>,
    kinds: IntKinds,
) -> Result<Int<'ctx>, CodegenError> {
    let target = cg.ir().int_type_of(kinds.target);
    Ok(cg
        .ir()
        .int_resize(value, target, kinds.reading(), labels::LL_CONVERT_VALUE)?)
}

/// `T::from(x)` for an integer `x`: `{ fits, x as T }`.
///
/// The flag is the negation of the two misses, so a source that cannot miss a
/// bound pays for neither compare, and a source that cannot miss either (a
/// widening) carries the constant `true`.
pub(super) fn fallible_int_narrow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
    c: &HirCastExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let kinds = IntKinds::of(c)?;
    let value = downcast::expect_int(
        conversion.value,
        "FallibleIntNarrowing operand lowers to an integer",
    )?;
    let payload = at_target_width(cg, value, kinds)?;
    let fits = match c.narrowing_fit.value {
        NarrowingFit::SignedValue => cg.ir().const_bool(true),
        NarrowingFit::Unknown => fits_window(cg, value, kinds)?,
    };
    nullable::present_when(cg, &c.to, fits, payload.into())
}

/// The predicate "no bound is missed" for `value`.
fn fits_window<'ctx, 'hir>(
    cg: &ProgramCodegen<'ctx, 'hir>,
    value: Int<'ctx>,
    kinds: IntKinds,
) -> Result<Cond<'ctx>, CodegenError> {
    let misses = bound_misses(cg, value, kinds)?;
    let missed = match (misses.below, misses.above) {
        (None, None) => return Ok(cg.ir().const_bool(true)),
        (Some(only), None) | (None, Some(only)) => only,
        (Some(below), Some(above)) => cg.ir().cond_or(below, above, labels::LL_CONVERT_MISS)?,
    };
    Ok(cg.ir().cond_not(missed, labels::LL_CONVERT_FITS)?)
}

/// `T::clamp(x)` for an integer `x`: the operand at the target's width, replaced
/// by the floor when it is under it and by the ceiling when it is over it.
pub(super) fn saturating_int_narrow<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
    c: &HirCastExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let kinds = IntKinds::of(c)?;
    let value = downcast::expect_int(
        conversion.value,
        "SaturatingIntNarrowing operand lowers to an integer",
    )?;
    let mut result = at_target_width(cg, value, kinds)?;
    if c.narrowing_fit.value == NarrowingFit::SignedValue {
        return Ok(result.into());
    }
    let misses = bound_misses(cg, value, kinds)?;
    if let Some(below) = misses.below {
        let floor = cg.ir().const_of_kind(kinds.target, kinds.target.min());
        result = cg
            .ir()
            .select(below, floor, result, labels::LL_CONVERT_CLAMP_LOW)?;
    }
    if let Some(above) = misses.above {
        let ceiling = cg.ir().const_of_kind(kinds.target, kinds.target.max());
        result = cg
            .ir()
            .select(above, ceiling, result, labels::LL_CONVERT_CLAMP_HIGH)?;
    }
    Ok(result.into())
}

/// The last Unicode code point.
const MAX_CODE_POINT: i64 = 0x10_FFFF;

/// The first of the surrogate block, which no scalar value occupies.
const SURROGATE_FIRST: i64 = 0xD800;

/// The last of the surrogate block.
const SURROGATE_LAST: i64 = 0xDFFF;

/// `char::from(n)` for an integer `n`: present when `n` is a Unicode scalar value.
///
/// The operand is read at 64 bits as its own type reads it, so a negative
/// number becomes a huge unsigned one and fails the single upper-bound compare
/// with every value past the last code point. The surrogate block is the one
/// hole inside the range.
pub(super) fn fallible_codepoint<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
    c: &HirCastExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(source) = c.expr.ty.int_kind() else {
        return Err(internal_err(msg::CONVERSION_CAST_NOT_NUMERIC));
    };
    let value = downcast::expect_int(
        conversion.value,
        "FallibleCodepoint operand lowers to an integer",
    )?;
    let wide_repr = cg.ir().int_type(IntBits::B64);
    let wide = cg.ir().int_resize(
        value,
        wide_repr,
        Signedness::from_signed(source.is_signed()),
        labels::LL_CONVERT_VALUE,
    )?;
    let char_repr = downcast::expect_int_type(
        cg.mcg.type_mapper.map(&HirType::Char)?,
        "a char lowers to an integer",
    )?;
    let payload = cg.ir().int_resize(
        wide,
        char_repr,
        Signedness::Unsigned,
        labels::LL_CONVERT_VALUE,
    )?;

    let last = cg.ir().const_i64(MAX_CODE_POINT);
    let in_range = cg.ir().int_compare(
        IntCmp::unsigned(OrderRel::Le),
        wide,
        last,
        labels::LL_CONVERT_CODEPOINT_RANGE,
    )?;
    let first_surrogate = cg.ir().const_i64(SURROGATE_FIRST);
    let last_surrogate = cg.ir().const_i64(SURROGATE_LAST);
    let from_first = cg.ir().int_compare(
        IntCmp::unsigned(OrderRel::Ge),
        wide,
        first_surrogate,
        labels::LL_CONVERT_SURROGATE_FROM,
    )?;
    let to_last = cg.ir().int_compare(
        IntCmp::unsigned(OrderRel::Le),
        wide,
        last_surrogate,
        labels::LL_CONVERT_SURROGATE_TO,
    )?;
    let surrogate = cg
        .ir()
        .cond_and(from_first, to_last, labels::LL_CONVERT_SURROGATE)?;
    let outside = cg
        .ir()
        .cond_not(surrogate, labels::LL_CONVERT_NOT_SURROGATE)?;
    let scalar = cg
        .ir()
        .cond_and(in_range, outside, labels::LL_CONVERT_CODEPOINT)?;
    nullable::present_when(cg, &c.to, scalar, payload.into())
}

/// `T::from(f)` for a float `f`: present exactly when `f` names an integer the
/// target holds — not a NaN, not an infinity, no fraction, inside the window.
///
/// Every compare runs at double precision, where the target's floor and the
/// first value past its ceiling are both exact (the latter is a power of two).
/// The window test rejects what the saturating conversion would clamp, and the
/// round trip through the integer rejects a fraction.
pub(super) fn fallible_float_to_int<'ctx, 'hir>(
    cg: &mut ProgramCodegen<'ctx, 'hir>,
    conversion: Conversion<'ctx>,
    c: &HirCastExpr,
) -> Result<Value<'ctx>, CodegenError> {
    let Some(target) = c.to.peel_nullable().int_kind() else {
        return Err(internal_err(msg::CONVERSION_CAST_NOT_NUMERIC));
    };
    let operand = downcast::expect_float(
        conversion.value,
        "FallibleFloatToInt operand lowers to a float",
    )?;
    let double = cg.ir().float_type(FloatBits::B64);
    let wide = match operand.repr().bits()? {
        FloatBits::B64 => operand,
        FloatBits::B32 => cg
            .ir()
            .float_ext(operand, double, labels::LL_CONVERT_FLOAT_WIDE)?,
    };
    let floor = cg.ir().const_float(FloatBits::B64, target.min() as f64);
    // `max + 1` is a power of two, exact in a double.
    let past_ceiling = cg
        .ir()
        .const_float(FloatBits::B64, (target.max() + 1) as f64);
    let from_floor = cg.ir().float_compare(
        FloatCmp::Ge,
        wide,
        floor,
        labels::LL_CONVERT_FLOAT_FROM_FLOOR,
    )?;
    let below_ceiling = cg.ir().float_compare(
        FloatCmp::Lt,
        wide,
        past_ceiling,
        labels::LL_CONVERT_FLOAT_BELOW_CEILING,
    )?;
    let in_window = cg.ir().cond_and(
        from_floor,
        below_ceiling,
        labels::LL_CONVERT_FLOAT_IN_WINDOW,
    )?;

    let target_signedness = match target.is_signed() {
        true => ScalarSignedness::Signed,
        false => ScalarSignedness::Unsigned,
    };
    let integer_repr = cg.ir().int_type_of(target);
    let integer = downcast::expect_int(
        float_to_int(
            cg,
            Conversion {
                value: operand.into(),
                target: Repr::from(integer_repr),
                signedness: target_signedness,
            },
        )?,
        "FloatToInt cast yields an integer",
    )?;
    let back = cg.ir().int_to_float(
        integer,
        double,
        Signedness::from_signed(target.is_signed()),
        labels::LL_CONVERT_FLOAT_ROUND_TRIP,
    )?;
    let integral =
        cg.ir()
            .float_compare(FloatCmp::Eq, back, wide, labels::LL_CONVERT_FLOAT_INTEGRAL)?;
    let exact = cg
        .ir()
        .cond_and(in_window, integral, labels::LL_CONVERT_FLOAT_EXACT)?;
    nullable::present_when(cg, &c.to, exact, integer.into())
}
