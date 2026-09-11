//! The bitwise operators, over any integer width or lane count.
//!
//! `and` / `or` / `xor` / `not` and the two shifts: one family, where the
//! previous split put `and` in one file and `xor` in another with nothing
//! saying which was where.
//!
//! Generic over [`IntMathValue`], so a lane-wise `<N x iM>` takes the same door
//! as a scalar — LLVM's own shape for these.

use inkwell::values::IntMathValue;

use super::{FnBuilder, IrResult};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Bitwise `not value`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn not<T: IntMathValue<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_not(value, name)?)
    }

    /// Bitwise `lhs ^ rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn xor<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_xor(lhs, rhs, name)?)
    }

    /// Bitwise `lhs | rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn or<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_or(lhs, rhs, name)?)
    }
    /// Bitwise `lhs & rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn and<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_and(lhs, rhs, name)?)
    }

    /// Logical `lhs << rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn left_shift<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_left_shift(lhs, rhs, name)?)
    }

    /// `lhs >> rhs` — arithmetic (sign-extending) when `sign_extend`, logical
    /// (zero-filling) otherwise. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn right_shift<T: IntMathValue<'ctx>>(
        &self,
        lhs: T,
        rhs: T,
        sign_extend: bool,
        name: &str,
    ) -> IrResult<T> {
        Ok(self
            .builder
            .build_right_shift(lhs, rhs, sign_extend, name)?)
    }
}
