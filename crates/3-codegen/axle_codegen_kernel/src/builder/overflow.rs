//! Checked-arithmetic intrinsics — the `{ iN, i1 }` call-and-unpack shape.
//!
//! LLVM's `llvm.{u,s}{add,sub,mul}.with.overflow.iN` return a two-field
//! struct: the wrapped result, and the bit saying the operation overflowed.
//! Using one therefore means building the `{ iN, i1 }` signature, calling it,
//! and extracting both fields — the same six steps at every site, each one
//! re-deriving the struct shape and re-asserting the field types.
//!
//! [`FnBuilder::overflow_intrinsic_type`] builds the signature and
//! [`FnBuilder::call_overflow_intrinsic`] performs the call and hands back the
//! `(value, overflowed)` pair already downcast. Declaring the intrinsic stays
//! with the back-end: the declaration is module state (and usually cached),
//! which this carrier does not hold.

use inkwell::types::{FunctionType, IntType, StructType};
use inkwell::values::{FunctionValue, IntValue};

use super::CallArgs;
use super::{call_site_basic, expect_int, expect_struct, Cond, FnBuilder, IrError, IrResult};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// The `{ int_ty, i1 }(int_ty, int_ty)` signature every
    /// `llvm.*.with.overflow.*` intrinsic on `int_ty` has, for the back-end to
    /// declare the intrinsic against.
    pub fn overflow_intrinsic_type(&self, int_ty: IntType<'ctx>) -> FunctionType<'ctx> {
        self.overflow_result_type(int_ty)
            .fn_type(&[int_ty.into(), int_ty.into()], false)
    }

    /// The `{ int_ty, i1 }` pair an overflow intrinsic returns.
    pub fn overflow_result_type(&self, int_ty: IntType<'ctx>) -> StructType<'ctx> {
        self.ctx
            .struct_type(&[int_ty.into(), self.ctx.bool_type().into()], false)
    }

    /// Call an already-declared overflow intrinsic and unpack its result.
    ///
    /// Returns `(value, overflowed)`: the wrapped result, and the [`Cond`] that
    /// is `true` exactly when the operation overflowed. Both come back
    /// downcast, so a caller reads the overflow bit without restating the
    /// struct's shape.
    ///
    /// `intrinsic` must have been declared with
    /// [`Self::overflow_intrinsic_type`] — a signature mismatch surfaces as
    /// [`IrError::Shape`](crate::ir::IrError::Shape) rather than a wrong-typed value flowing on.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) when the call yields no value, or when the result is
    /// not the expected `{ iN, i1 }` pair; otherwise propagates the inkwell
    /// [`BuilderError`](inkwell::builder::BuilderError)(inkwell::builder::BuilderError).
    pub fn call_overflow_intrinsic(
        &self,
        intrinsic: FunctionValue<'ctx>,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        call_name: &str,
        value_name: &str,
        overflow_name: &str,
    ) -> IrResult<(IntValue<'ctx>, Cond<'ctx>)> {
        let args = CallArgs::new().and(lhs).and(rhs);
        let site = self.call(intrinsic, &args, call_name)?;
        let returned = call_site_basic(site)
            .ok_or_else(|| IrError::shape("overflow intrinsic returned no value"))?;
        let pair = expect_struct(
            returned,
            "an overflow intrinsic returns a { iN, i1 } struct",
        )?;

        let value = expect_int(
            self.builder.build_extract_value(pair, 0, value_name)?,
            "field 0 of an overflow intrinsic's result is the wrapped iN value",
        )?;
        let overflowed = expect_int(
            self.builder.build_extract_value(pair, 1, overflow_name)?,
            "field 1 of an overflow intrinsic's result is the i1 overflow bit",
        )?;
        Ok((value, Cond::wrap(overflowed)))
    }
}
