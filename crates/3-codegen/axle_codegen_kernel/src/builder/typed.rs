//! The value type an LLVM type produces, so a door handed a type can answer at
//! it.
//!
//! `build_load(i64_ty, …)` yields an `i64` and `build_bit_cast(v, f64_ty, …)`
//! yields an `f64`, but inkwell types both as `BasicValueEnum` and the caller
//! reads the answer back with a downcast it already stated in the argument. The
//! type was there; only the association was missing.
//!
//! Sealed to inkwell's six basic types: it names a fact about LLVM, not an
//! extension point.

use inkwell::types::{
    ArrayType, BasicType, BasicTypeEnum, FloatType, IntType, PointerType, StructType, VectorType,
};
use inkwell::values::{
    ArrayValue, BasicValue, BasicValueEnum, FloatValue, IntValue, PointerValue, StructValue,
    VectorValue,
};

use super::{IrError, IrResult};

/// The value a load or a cast at this type comes back as.
///
/// A mismatch is LLVM contradicting the type it was handed, so the refusal is
/// one message rather than a per-type family.
const NOT_THE_TYPE_ASKED_FOR: &str = "the value is not of the type the operation was given";

/// An LLVM type paired with the value kind it produces.
pub trait TypedAs<'ctx>: BasicType<'ctx> + sealed::Sealed {
    /// What a value of this type is read back as.
    type Value: BasicValue<'ctx> + TryFrom<BasicValueEnum<'ctx>>;
}

mod sealed {
    pub trait Sealed {}
}

/// A value read back as the kind it went in as.
///
/// What `select` / `blend` / `insert_value` need: the operand's own type is the
/// answer's, and inkwell widens it on the way out.
pub trait SameKind<'ctx>: BasicValue<'ctx> + TryFrom<BasicValueEnum<'ctx>> {}
impl<'ctx, V: BasicValue<'ctx> + TryFrom<BasicValueEnum<'ctx>>> SameKind<'ctx> for V {}

/// Read `value` back as the kind `V` it went in as.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when LLVM answered at another
/// kind than the operands'.
pub(super) fn same<'ctx, V: SameKind<'ctx>>(value: BasicValueEnum<'ctx>) -> IrResult<V> {
    V::try_from(value).map_err(|_| IrError::shape(NOT_THE_TYPE_ASKED_FOR))
}

/// Read `value` at the type `T` announced, refusing the contradiction.
///
/// # Errors
/// [`IrError::Shape`](crate::ir::IrError::Shape) when LLVM answered at another
/// type than the one it was given.
pub(super) fn at<'ctx, T: TypedAs<'ctx>>(value: BasicValueEnum<'ctx>) -> IrResult<T::Value> {
    T::Value::try_from(value).map_err(|_| IrError::shape(NOT_THE_TYPE_ASKED_FOR))
}

macro_rules! typed_as {
    ($($ty:ident => $val:ident),* $(,)?) => {$(
        impl sealed::Sealed for $ty<'_> {}
        impl<'ctx> TypedAs<'ctx> for $ty<'ctx> {
            type Value = $val<'ctx>;
        }
    )*};
}

typed_as! {
    IntType => IntValue,
    FloatType => FloatValue,
    PointerType => PointerValue,
    StructType => StructValue,
    ArrayType => ArrayValue,
    VectorType => VectorValue,
}

// The enum answers as itself, for a caller that holds a type it has not
// narrowed. Its `TryFrom` is the reflexive one, so `at` cannot refuse.
impl sealed::Sealed for BasicTypeEnum<'_> {}
impl<'ctx> TypedAs<'ctx> for BasicTypeEnum<'ctx> {
    type Value = BasicValueEnum<'ctx>;
}
