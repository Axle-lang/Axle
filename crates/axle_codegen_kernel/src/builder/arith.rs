//! [`FnBuilder`] integer arithmetic / bitwise / `select` / cast operations.
//!
//! Third `impl` block for [`super::FnBuilder`] — the wrapping and `nsw`
//! integer arithmetic, `and`, the branch-free `select`, and the
//! pointer/integer width casts, split from the memory / call ops in
//! `ops.rs` to keep each file under the length cap. Being a descendant
//! module of the struct's, it reaches the private `builder` field
//! directly.

use inkwell::types::{FloatType, IntType};
use inkwell::values::{BasicValue, BasicValueEnum, FloatValue, IntValue, PointerValue};

use super::{FnBuilder, IrResult};

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Integer `lhs + rhs` (two's-complement wrapping).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_add(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_add(lhs, rhs, name)?)
    }

    /// Integer `lhs - rhs` (two's-complement wrapping).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_sub(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_sub(lhs, rhs, name)?)
    }

    /// Integer `lhs * rhs` (two's-complement wrapping).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_mul(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_mul(lhs, rhs, name)?)
    }

    /// Integer `lhs + rhs` with `nsw` (no signed wrap): signed overflow is
    /// poison, so an induction variable proven in-range keeps the canonical
    /// shape SCEV / IndVarSimplify expect.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_nsw_add(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_nsw_add(lhs, rhs, name)?)
    }

    /// Bitwise `lhs & rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn and(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_and(lhs, rhs, name)?)
    }

    /// `cond ? then : els` as an SSA `select` (no branch, both arms already
    /// evaluated). `cond` is an `i1`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn select<V: BasicValue<'ctx>>(
        &self,
        cond: IntValue<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_select(cond, then, els, name)?)
    }

    /// Reinterpret `ptr` as the integer type `int_ty` (`ptrtoint`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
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
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_z_extend(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_z_extend(value, ty, name)?)
    }

    /// Sign-extend `value` to the wider integer type `ty`. Use
    /// [`Self::int_s_extend_or_bit_cast`] when `value` may already be `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn int_s_extend(
        &self,
        value: IntValue<'ctx>,
        ty: IntType<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_int_s_extend(value, ty, name)?)
    }

    /// Logical `lhs << rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn left_shift(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self.builder.build_left_shift(lhs, rhs, name)?)
    }

    /// `lhs >> rhs` — arithmetic (sign-extending) when `sign_extend`, logical
    /// (zero-filling) otherwise.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
    pub fn right_shift(
        &self,
        lhs: IntValue<'ctx>,
        rhs: IntValue<'ctx>,
        sign_extend: bool,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        Ok(self
            .builder
            .build_right_shift(lhs, rhs, sign_extend, name)?)
    }

    /// Signed integer → float conversion (`sitofp`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`].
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
}
