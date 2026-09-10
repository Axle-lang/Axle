//! [`FnBuilder`] integer / float arithmetic, bitwise, `select`, and cast
//! operations.
//!
//! Third `impl` block for [`super::FnBuilder`]. The arithmetic / bitwise ops
//! are generic over inkwell's `IntMathValue` / `FloatMathValue`, so one wrapper
//! serves both the scalar (`IntValue` / `FloatValue`) and the SIMD
//! (`VectorValue`) path — the caller's element type flows through `T`. That
//! holds for `select` and the width casts too: their type argument is
//! `T::BaseType`, an `IntType` for a scalar and a `VectorType` for a vector, so
//! a lane-wise `sext` / `trunc` / `select` needs no separate wrapper. Only
//! `ptr_to_int` / `int_to_ptr` stay scalar, pointers having no lane form here.
//! Split from the
//! memory / call ops in `ops.rs` to keep each file under the length cap; being
//! a descendant module of the struct's, it reaches the private `builder` field
//! directly.

use inkwell::types::{FloatType, IntType, PointerType};
use inkwell::values::{
    BasicValue, BasicValueEnum, FloatMathValue, FloatValue, IntMathValue, IntValue, PointerValue,
    VectorValue,
};

use super::{Cond, FnBuilder, IrError, IrResult};

/// Names for the intermediate values of the high-multiply sequence. The
/// caller names the *result*; these name the steps, so the printed IR reads
/// as one `mulhi` rather than four anonymous temporaries.
const MULHI_L128: &str = "mulhi.l128";
const MULHI_M128: &str = "mulhi.m128";
const MULHI_PROD: &str = "mulhi.prod";
const MULHI_HI: &str = "mulhi.hi";

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Integer `lhs + rhs` (two's-complement wrapping), scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_add<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_int_add(lhs, rhs, name)?)
    }

    /// Integer `lhs - rhs` (two's-complement wrapping), scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_sub<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_int_sub(lhs, rhs, name)?)
    }

    /// Integer `lhs * rhs` (two's-complement wrapping), scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_mul<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_int_mul(lhs, rhs, name)?)
    }

    /// Signed integer `lhs / rhs` (`sdiv`) — the caller guards the UB shapes
    /// (`r == 0`, `INT_MIN / -1`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_signed_div<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_int_signed_div(lhs, rhs, name)?)
    }

    /// Unsigned integer `lhs / rhs` (`udiv`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_unsigned_div<T: IntMathValue<'ctx>>(
        &self,
        lhs: T,
        rhs: T,
        name: &str,
    ) -> IrResult<T> {
        Ok(self.builder.build_int_unsigned_div(lhs, rhs, name)?)
    }

    /// Signed integer `lhs % rhs` (`srem`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_signed_rem<T: IntMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_int_signed_rem(lhs, rhs, name)?)
    }

    /// Unsigned integer `lhs % rhs` (`urem`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_unsigned_rem<T: IntMathValue<'ctx>>(
        &self,
        lhs: T,
        rhs: T,
        name: &str,
    ) -> IrResult<T> {
        Ok(self.builder.build_int_unsigned_rem(lhs, rhs, name)?)
    }

    /// Integer `-value` (`0 - value`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_neg<T: IntMathValue<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_int_neg(value, name)?)
    }

    /// Float `lhs + rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_add<T: FloatMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_float_add(lhs, rhs, name)?)
    }

    /// Float `lhs - rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_sub<T: FloatMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_float_sub(lhs, rhs, name)?)
    }

    /// Float `lhs * rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_mul<T: FloatMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_float_mul(lhs, rhs, name)?)
    }

    /// Float `lhs / rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_div<T: FloatMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_float_div(lhs, rhs, name)?)
    }

    /// Float `lhs % rhs` (`frem`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_rem<T: FloatMathValue<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_float_rem(lhs, rhs, name)?)
    }

    /// Float `-value`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_neg<T: FloatMathValue<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        Ok(self.builder.build_float_neg(value, name)?)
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

    /// Signed high-multiply: the high 64 bits of the 128-bit signed product
    /// `l * m`, i.e. `mulhiₛ(l, m) = (sext₁₂₈(l) * sext₁₂₈(m)) >>ₛ 64`
    /// truncated back to `i64`. The kernel primitive behind every magic-
    /// multiply division lowering (both the compile-time constant-divisor
    /// path and the loop-invariant runtime-divisor path), so the one shape
    /// LLVM recognises as a single `imul`-and-take-high lives in exactly one
    /// place. Both operands must be `i64`.
    ///
    /// # Errors
    /// [`IrError::Shape`](crate::ir::IrError::Shape) if either operand is not `i64`; otherwise
    /// propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn mulhi_signed(
        &self,
        l: IntValue<'ctx>,
        m: IntValue<'ctx>,
        name: &str,
    ) -> IrResult<IntValue<'ctx>> {
        if l.get_type().get_bit_width() != 64 || m.get_type().get_bit_width() != 64 {
            return Err(IrError::shape("mulhi_signed requires i64 operands"));
        }
        let wide = self.ctx.i128_type();
        let l128 = self.builder.build_int_s_extend(l, wide, MULHI_L128)?;
        let m128 = self.builder.build_int_s_extend(m, wide, MULHI_M128)?;
        let prod = self.builder.build_int_mul(l128, m128, MULHI_PROD)?;
        let sh = wide.const_int(64, false);
        let hi = self.builder.build_right_shift(prod, sh, true, MULHI_HI)?;
        Ok(self
            .builder
            .build_int_truncate(hi, self.ctx.i64_type(), name)?)
    }

    /// `cond ? then : els` as an SSA `select` (no branch, both arms already
    /// evaluated). `cond` is an `i1`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn select<V: BasicValue<'ctx>>(
        &self,
        cond: Cond<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_select(cond.as_int(), then, els, name)?)
    }

    /// `a || b`, as a predicate.
    ///
    /// The combination of two truths is a truth, so it answers a [`Cond`]
    /// rather than sending the caller back through the integer `or` — the one
    /// place the type could be laundered without writing anything that reads
    /// wrong. Both operands are evaluated: this is the branchless combination,
    /// not the source language's short-circuiting `||`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn cond_or(&self, a: Cond<'ctx>, b: Cond<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        Ok(Cond::wrap(self.builder.build_or(
            a.as_int(),
            b.as_int(),
            name,
        )?))
    }

    /// `!a`, as a predicate.
    ///
    /// Emitted as `xor a, true` — LLVM's spelling for a one-bit negation, and
    /// the reason this is not the integer `not`, which would flip every bit of
    /// a wider value and hand back something no longer a truth.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn cond_not(&self, a: Cond<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        Ok(Cond::wrap(self.builder.build_not(a.as_int(), name)?))
    }

    /// `a && b`, as a predicate. See [`Self::cond_or`] — same reading, and the
    /// same "both operands are evaluated".
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn cond_and(&self, a: Cond<'ctx>, b: Cond<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        Ok(Cond::wrap(self.builder.build_and(
            a.as_int(),
            b.as_int(),
            name,
        )?))
    }

    /// Lane-wise blend: each lane of `mask` picks that lane from `then` or
    /// from `els`.
    ///
    /// LLVM spells it with the same `select`, which is why it needs a name of
    /// its own here: a vector mask answers per lane, with no arm taken or
    /// skipped, so it is not a [`Cond`]. Letting one operation accept both
    /// would put back the conflation `Cond` exists to remove.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn blend<V: BasicValue<'ctx>>(
        &self,
        mask: VectorValue<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<BasicValueEnum<'ctx>> {
        Ok(self.builder.build_select(mask, then, els, name)?)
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
