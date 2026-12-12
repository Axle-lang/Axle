//! The value kind a representation produces, so a door given a type can
//! answer at it.
//!
//! A load at an integer representation yields an integer and a cast to a float
//! representation yields a float, but LLVM types both answers as the union and
//! the caller narrows them back with a question it already settled in the
//! argument. The type was there; only the association was missing.
//!
//! Sealed to the kinds LLVM has: it names a fact about LLVM, not an extension
//! point.

use crate::builder::{
    sealed, ArrayRepr, FloatRepr, FromValue, IntRepr, IrError, IrResult, PointerRepr, Repr,
    StructRepr, Value, VectorRepr,
};

/// LLVM answered at another kind than the one the operation was given.
///
/// One message rather than a per-kind family: the fault is LLVM contradicting
/// the type it was handed, which is the same fault whichever type that was.
const NOT_THE_TYPE_ASKED_FOR: &str = "the value is not of the type the operation was given";

/// A representation paired with the value kind it produces.
pub trait TypedAs<'ctx>: Into<Repr<'ctx>> + sealed::Sealed {
    /// What a value of this representation is read back as.
    type Value: FromValue<'ctx>;
}

/// Read `value` back at the kind `V` it went in as.
///
/// What `select` and `blend` need: the operands' own kind is the answer's, and
/// LLVM widens it on the way out.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when LLVM answered at another
/// kind than the operands'.
pub(in crate::builder) fn same<'ctx, V: FromValue<'ctx>>(value: Value<'ctx>) -> IrResult<V> {
    V::from_value(value).ok_or_else(|| IrError::shape(NOT_THE_TYPE_ASKED_FOR))
}

/// Read `value` at the representation `T` announced, refusing the
/// contradiction.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when LLVM answered at another
/// type than the one it was given.
pub(in crate::builder) fn at<'ctx, T: TypedAs<'ctx>>(value: Value<'ctx>) -> IrResult<T::Value> {
    T::Value::from_value(value).ok_or_else(|| IrError::shape(NOT_THE_TYPE_ASKED_FOR))
}

macro_rules! typed_as {
    ($($repr:ident => $value:ident),* $(,)?) => {$(
        impl<'ctx> TypedAs<'ctx> for $repr<'ctx> {
            type Value = crate::builder::$value<'ctx>;
        }
    )*};
}

typed_as! {
    IntRepr => Int,
    FloatRepr => Float,
    PointerRepr => Pointer,
    StructRepr => Struct,
    ArrayRepr => Array,
    VectorRepr => Vector,
}

// The un-narrowed representation answers as the un-narrowed value, for a
// caller holding a type it has not asked about. Its narrowing is the
// reflexive one, so `at` cannot refuse.
impl<'ctx> TypedAs<'ctx> for Repr<'ctx> {
    type Value = Value<'ctx>;
}
