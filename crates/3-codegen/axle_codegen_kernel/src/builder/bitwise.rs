//! The bitwise operators, over any integer width or lane count.
//!
//! `and` / `or` / `xor` / `not` and the two shifts: one family, where the
//! previous split put `and` in one file and `xor` in another with nothing
//! saying which was where.
//!
//! Generic over [`IntOperand`], so a lane-wise `<N x iM>` takes the same door
//! as a scalar — LLVM's own shape for these. The descent to LLVM is
//! [`super::arith`]'s, written once for the three operand-generic families.

use inkwell::builder::Builder;

use super::{FnBuilder, IntOperand, IrResult, Signedness};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Bitwise `not value`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn not<T: IntOperand<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        self.int_unary(value, name, Builder::build_not)
    }

    /// Bitwise `lhs ^ rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn xor<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_xor)
    }

    /// Bitwise `lhs | rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn or<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_or)
    }

    /// Bitwise `lhs & rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn and<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_and)
    }

    /// Logical `lhs << rhs`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn left_shift<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_left_shift)
    }

    /// `lhs >> rhs`, `of` deciding what fills the vacated high bits: the sign
    /// bit for the signed reading (`ashr`), zero for the unsigned one
    /// (`lshr`).
    ///
    /// The two are one door because the operand decides between them and
    /// nothing else does — a caller holding a signedness would otherwise pick
    /// the instruction itself, which is the choice this makes for it.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn right_shift<T: IntOperand<'ctx>>(
        &self,
        lhs: T,
        rhs: T,
        of: Signedness,
        name: &str,
    ) -> IrResult<T> {
        match of {
            Signedness::Signed => self.int_binary(lhs, rhs, name, arithmetic_shift),
            Signedness::Unsigned => self.int_binary(lhs, rhs, name, logical_shift),
        }
    }
}

/// `ashr` — the sign-replicating right shift, as a two-operand instruction.
///
/// inkwell spells both shifts through one constructor with a flag, so the two
/// readings become two names here and [`FnBuilder::right_shift`] picks between
/// them the way every other door in this family picks its instruction.
fn arithmetic_shift<'ctx, T: inkwell::values::IntMathValue<'ctx>>(
    builder: &Builder<'ctx>,
    lhs: T,
    rhs: T,
    name: &str,
) -> Result<T, inkwell::builder::BuilderError> {
    builder.build_right_shift(lhs, rhs, true, name)
}

/// `lshr` — the zero-filling right shift. See [`arithmetic_shift`].
fn logical_shift<'ctx, T: inkwell::values::IntMathValue<'ctx>>(
    builder: &Builder<'ctx>,
    lhs: T,
    rhs: T,
    name: &str,
) -> Result<T, inkwell::builder::BuilderError> {
    builder.build_right_shift(lhs, rhs, false, name)
}
