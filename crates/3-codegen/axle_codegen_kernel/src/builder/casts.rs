//! Moving a value between representations: widths, signedness, float radix,
//! and the pointer/integer boundary.
//!
//! One family because the question is one — *what does this value become at
//! another type* — and splitting it by operand kind is what put a `bit_cast`
//! and a `ptr_to_int` in two files.
//!
//! Every one of them names the destination type, and every one answers at it
//! ([`TypedAs`](super::TypedAs)) rather than at the enum inkwell widens to.

use inkwell::types::{FloatType, IntType, PointerType};
use inkwell::values::{BasicValue, FloatValue, IntMathValue, IntValue, PointerValue};

use super::{typed, FnBuilder, IrResult, TypedAs};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Sign-extend (or bit-cast when already wide enough) `value` to
    /// `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_s_extend_or_bit_cast(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self
            .builder
            .build_int_s_extend_or_bit_cast(value, ty, name)?)
    }

    /// Zero-extend (or bit-cast) `value` to `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_z_extend_or_bit_cast(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self
            .builder
            .build_int_z_extend_or_bit_cast(value, ty, name)?)
    }

    /// Truncate `value` to the narrower float type `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_trunc(
        &self,
        value: FloatValue<'ctx>,
        ty: FloatType<'ctx>,
        name: &str,
    ) -> IrResult<FloatValue<'ctx>> {
        Ok(self.builder.build_float_trunc(value, ty, name)?)
    }

    /// Extend `value` to the wider float type `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_ext(
        &self,
        value: FloatValue<'ctx>,
        ty: FloatType<'ctx>,
        name: &str,
    ) -> IrResult<FloatValue<'ctx>> {
        Ok(self.builder.build_float_ext(value, ty, name)?)
    }

    /// Bit-cast `value` to `ty` (no bit reinterpretation cost).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn bit_cast<V: BasicValue<'ctx>, T: TypedAs<'ctx>>(
        &self,
        value: V,
        ty: T,
        name: &str,
    ) -> IrResult<T::Value> {
        typed::at::<T>(self.builder.build_bit_cast(value, ty, name)?)
    }
    /// Reinterpret `ptr` as the integer type `int_ty` (`ptrtoint`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn ptr_to_int(
        &self,
        ptr: PointerValue<'ctx>,
        int_ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_ptr_to_int(ptr, int_ty, name)?)
    }

    /// Zero-extend `value` to the wider integer type `ty`. Use
    /// [`Self::int_z_extend_or_bit_cast`] when `value` may already be `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_z_extend<T: IntMathValue<'ctx>>(
        &self,
        value: T,
        ty: T::BaseType,
        name: &str,
    ) -> IrResult<T> {
        Ok(self.builder.build_int_z_extend(value, ty, name)?)
    }

    /// Resize `value` to `ty` in whichever direction the widths call for —
    /// truncate, or extend with `is_signed` picking sign- vs zero-extension.
    ///
    /// Distinct from [`Self::int_truncate`] / [`Self::int_z_extend`] /
    /// [`Self::int_s_extend`], which each assert one direction: reach for this
    /// only where the relative widths are a runtime property of the operands
    /// (a cast whose target width comes from the source type), never to dodge
    /// knowing which way a conversion goes.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_cast_sign_flag(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        is_signed: bool,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self
            .builder
            .build_int_cast_sign_flag(value, ty, is_signed, name)?)
    }

    /// Sign-extend `value` to the wider integer type `ty`. Use
    /// [`Self::int_s_extend_or_bit_cast`] when `value` may already be `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_s_extend<T: IntMathValue<'ctx>>(
        &self,
        value: T,
        ty: T::BaseType,
        name: &str,
    ) -> IrResult<T> {
        Ok(self.builder.build_int_s_extend(value, ty, name)?)
    }

    /// Truncate `value` to the narrower integer type `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_truncate<T: IntMathValue<'ctx>>(
        &self,
        value: T,
        ty: T::BaseType,
        name: &str,
    ) -> IrResult<T> {
        Ok(self.builder.build_int_truncate(value, ty, name)?)
    }

    /// Signed integer → float conversion (`sitofp`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn signed_int_to_float(
        &self,
        int: IntValue<'ctx>,
        float_ty: FloatType<'ctx>,
        name: &str,
    ) -> IrResult<FloatValue<'ctx>> {
        Ok(self
            .builder
            .build_signed_int_to_float(int, float_ty, name)?)
    }

    /// Unsigned integer → float conversion (`uitofp`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn unsigned_int_to_float(
        &self,
        int: IntValue<'ctx>,
        float_ty: FloatType<'ctx>,
        name: &str,
    ) -> IrResult<FloatValue<'ctx>> {
        Ok(self
            .builder
            .build_unsigned_int_to_float(int, float_ty, name)?)
    }

    /// Reinterpret `int` as a pointer of type `ptr_ty` (`inttoptr`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_to_ptr(
        &self,
        int: IntValue<'ctx>,
        ptr_ty: PointerType<'ctx>,
        name: &str,
    ) -> IrResult<PointerValue<'ctx>> {
        Ok(self.builder.build_int_to_ptr(int, ptr_ty, name)?)
    }
}
