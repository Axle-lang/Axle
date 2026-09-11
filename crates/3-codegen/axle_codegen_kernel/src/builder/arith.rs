//! Integer and float arithmetic, and the choices made on a predicate.
//!
//! Generic over inkwell's `IntMathValue` / `FloatMathValue`, so one wrapper
//! serves both the scalar and the SIMD path — the caller's element type flows
//! through `T`, and a lane-wise `add` needs no separate door. `select` and
//! `blend` answer at their operands' own kind for the same reason.
//!
//! The bitwise operators are [`super::bitwise`] and the width casts
//! [`super::casts`]: both are generic the same way, and both are their own
//! family rather than this one's tail.

use inkwell::values::{FloatMathValue, IntMathValue, IntValue, VectorValue};

use super::typed::{self, SameKind};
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
    pub fn select<V: SameKind<'ctx>>(
        &self,
        cond: Cond<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<V> {
        typed::same(self.builder.build_select(cond.as_int(), then, els, name)?)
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
    pub fn blend<V: SameKind<'ctx>>(
        &self,
        mask: VectorValue<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<V> {
        typed::same(self.builder.build_select(mask, then, els, name)?)
    }
}
