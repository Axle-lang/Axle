//! Typed downcasts from a [`BasicValueEnum`] — the `IrResult`
//! alternative to inkwell's panicking `into_*_value()`.
//!
//! A lowerer that knows an operand's LLVM kind states that knowledge as
//! the `invariant` message; a mismatch surfaces as a typed
//! [`IrError::Shape`] carrying it, instead of a process abort with no
//! diagnostic. Free functions (not methods): they touch no builder
//! state, only the value.

use inkwell::values::{
    AggregateValueEnum, BasicValueEnum, CallSiteValue, FloatValue, IntValue, PointerValue,
    StructValue, ValueKind, VectorValue,
};

use super::{IrError, IrResult};

/// Reduce a call site to the value it produced, or `None` for a void call.
///
/// inkwell returns a [`ValueKind`], so every caller that just wants to ask
/// "did this call produce a value?" would otherwise re-spell the same two-arm
/// match. Pair it with an [`expect_int`]-family downcast when the callee's
/// return type is known.
pub fn call_site_basic(site: CallSiteValue<'_>) -> Option<BasicValueEnum<'_>> {
    match site.try_as_basic_value() {
        ValueKind::Basic(v) => Some(v),
        ValueKind::Instruction(_) => None,
    }
}

/// `value` as an integer; `invariant` names the violated expectation on
/// mismatch.
///
/// # Errors
/// [`IrError::Shape`] carrying `invariant` when `value` is not an
/// integer.
pub fn expect_int<'ctx>(
    value: BasicValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<IntValue<'ctx>> {
    match value {
        BasicValueEnum::IntValue(v) => Ok(v),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::Shape(invariant)),
    }
}

/// `value` as a float; `invariant` names the violated expectation on
/// mismatch.
///
/// # Errors
/// [`IrError::Shape`] carrying `invariant` when `value` is not a float.
pub fn expect_float<'ctx>(
    value: BasicValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<FloatValue<'ctx>> {
    match value {
        BasicValueEnum::FloatValue(v) => Ok(v),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::Shape(invariant)),
    }
}

/// `value` as a pointer; `invariant` names the violated expectation on
/// mismatch.
///
/// # Errors
/// [`IrError::Shape`] carrying `invariant` when `value` is not a
/// pointer.
pub fn expect_ptr<'ctx>(
    value: BasicValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<PointerValue<'ctx>> {
    match value {
        BasicValueEnum::PointerValue(v) => Ok(v),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::Shape(invariant)),
    }
}

/// `value` as a struct aggregate; `invariant` names the violated
/// expectation on mismatch.
///
/// # Errors
/// [`IrError::Shape`] carrying `invariant` when `value` is not a
/// struct.
pub fn expect_struct<'ctx>(
    value: BasicValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<StructValue<'ctx>> {
    match value {
        BasicValueEnum::StructValue(v) => Ok(v),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::VectorValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::Shape(invariant)),
    }
}

/// An [`AggregateValueEnum`] (the result of `build_insert_value` /
/// `build_extract_value`) as a struct; `invariant` names the violated
/// expectation on mismatch. The companion of [`expect_struct`] for the
/// aggregate side, where the value is not a [`BasicValueEnum`].
///
/// # Errors
/// [`IrError::Shape`] carrying `invariant` when `agg` is an array, not a
/// struct.
pub fn expect_aggregate_struct<'ctx>(
    agg: AggregateValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<StructValue<'ctx>> {
    match agg {
        AggregateValueEnum::StructValue(v) => Ok(v),
        AggregateValueEnum::ArrayValue(_) => Err(IrError::Shape(invariant)),
    }
}

/// `value` as a (fixed-width) vector; `invariant` names the violated
/// expectation on mismatch.
///
/// # Errors
/// [`IrError::Shape`] carrying `invariant` when `value` is not a
/// fixed-width vector (a scalable vector is a distinct kind and is
/// refused too).
pub fn expect_vector<'ctx>(
    value: BasicValueEnum<'ctx>,
    invariant: &'static str,
) -> IrResult<VectorValue<'ctx>> {
    match value {
        BasicValueEnum::VectorValue(v) => Ok(v),
        BasicValueEnum::ArrayValue(_)
        | BasicValueEnum::IntValue(_)
        | BasicValueEnum::FloatValue(_)
        | BasicValueEnum::PointerValue(_)
        | BasicValueEnum::StructValue(_)
        | BasicValueEnum::ScalableVectorValue(_) => Err(IrError::Shape(invariant)),
    }
}
