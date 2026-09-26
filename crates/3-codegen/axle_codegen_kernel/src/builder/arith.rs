//! Integer and float arithmetic, and the choices made on a predicate.
//!
//! Generic over [`IntOperand`] / [`FloatOperand`], so one door serves both the
//! scalar and the SIMD path — the caller's kind flows through `T`, and a
//! lane-wise `add` needs no door of its own. `select` and `blend` answer at
//! their operands' own kind for the same reason.
//!
//! Each door is one line over [`FnBuilder::int_binary`] and its four
//! siblings, which are where the descent to LLVM and the climb back are
//! written — once, rather than at each of the fifteen. The bitwise operators
//! ([`super::bitwise`]) and the width casts ([`super::casts`]) are their own
//! families and not this one's tail, but they are generic the same way and
//! ride the same helpers, which is why those are visible to the whole
//! `builder` module rather than private here.

use inkwell::builder::{Builder, BuilderError};
use inkwell::values::IntValue;

use super::sealed::Wraps;
use super::typed;
use super::{
    Cond, FloatOperand, FnBuilder, FromValue, Int, IntCmp, IntOperand, IrError, IrResult, OrderRel,
    Signedness, Value, Vector,
};

/// The LLVM constructor a two-operand door names, at the operand's own type.
///
/// Written out because the doors take it by value: each names its instruction
/// and the shared helper does the rest, so the type appears once here instead
/// of at fifteen signatures.
type Binary<'ctx, T> = fn(&Builder<'ctx>, T, T, &str) -> Result<T, BuilderError>;

/// [`Binary`] for the one-operand instructions.
type Unary<'ctx, T> = fn(&Builder<'ctx>, T, &str) -> Result<T, BuilderError>;

/// [`Binary`] for the width casts: one operand and the type it lands at.
type Cast<'ctx, T, R> = fn(&Builder<'ctx>, T, R, &str) -> Result<T, BuilderError>;

/// Names for the intermediate values of the high-multiply sequence. The
/// caller names the *result*; these name the steps, so the printed IR reads
/// as one `mulhi` rather than four anonymous temporaries.
const MULHI_L128: &str = "mulhi.l128";
const MULHI_M128: &str = "mulhi.m128";
const MULHI_PROD: &str = "mulhi.prod";
const MULHI_HI: &str = "mulhi.hi";

impl<'ctx, 'a> FnBuilder<'ctx, 'a> {
    /// Emit `instruction` on two integer operands, answering at their kind.
    ///
    /// The one place the descent to LLVM and the climb back are written for
    /// the integer family. Each door above names its instruction and stops.
    pub(in crate::builder) fn int_binary<T: IntOperand<'ctx>>(
        &self,
        lhs: T,
        rhs: T,
        name: &str,
        instruction: Binary<'ctx, T::Llvm>,
    ) -> IrResult<T> {
        self.emit(|b| instruction(b, lhs.llvm(), rhs.llvm(), name))
    }

    /// [`Self::int_binary`] for the one-operand instructions.
    pub(in crate::builder) fn int_unary<T: IntOperand<'ctx>>(
        &self,
        value: T,
        name: &str,
        instruction: Unary<'ctx, T::Llvm>,
    ) -> IrResult<T> {
        self.emit(|b| instruction(b, value.llvm(), name))
    }

    /// [`Self::int_binary`] for the width casts, which answer at the operand's
    /// own kind and take the destination at that kind's representation.
    pub(in crate::builder) fn int_cast<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
        instruction: Cast<'ctx, T::Llvm, <T::Repr as Wraps<'ctx>>::Llvm>,
    ) -> IrResult<T> {
        self.emit(|b| instruction(b, value.llvm(), ty.llvm(), name))
    }

    /// [`Self::int_binary`] for the floating-point family.
    fn float_binary<T: FloatOperand<'ctx>>(
        &self,
        lhs: T,
        rhs: T,
        name: &str,
        instruction: Binary<'ctx, T::Llvm>,
    ) -> IrResult<T> {
        self.emit(|b| instruction(b, lhs.llvm(), rhs.llvm(), name))
    }

    /// [`Self::int_binary`] for two predicates, answering a predicate.
    ///
    /// The combination of two truths is a truth, so the answer is re-claimed
    /// rather than handed back as the integer LLVM sees.
    fn cond_binary(
        &self,
        lhs: Cond<'ctx>,
        rhs: Cond<'ctx>,
        name: &str,
        instruction: Binary<'ctx, IntValue<'ctx>>,
    ) -> IrResult<Cond<'ctx>> {
        self.emit(|b| instruction(b, lhs.as_int().llvm(), rhs.as_int().llvm(), name))
    }

    /// [`Self::float_binary`] for the one-operand instructions.
    fn float_unary<T: FloatOperand<'ctx>>(
        &self,
        value: T,
        name: &str,
        instruction: Unary<'ctx, T::Llvm>,
    ) -> IrResult<T> {
        self.emit(|b| instruction(b, value.llvm(), name))
    }

    /// Integer `lhs + rhs` (two's-complement wrapping), scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_add<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_add)
    }

    /// Integer `lhs - rhs` (two's-complement wrapping), scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_sub<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_sub)
    }

    /// Integer `lhs * rhs` (two's-complement wrapping), scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_mul<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_mul)
    }

    /// Signed integer `lhs / rhs` (`sdiv`) — the caller guards the UB shapes
    /// (`r == 0`, `INT_MIN / -1`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_signed_div<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_signed_div)
    }

    /// Unsigned integer `lhs / rhs` (`udiv`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_unsigned_div<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_unsigned_div)
    }

    /// Signed integer `lhs % rhs` (`srem`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_signed_rem<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_signed_rem)
    }

    /// Unsigned integer `lhs % rhs` (`urem`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_unsigned_rem<T: IntOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.int_binary(lhs, rhs, name, Builder::build_int_unsigned_rem)
    }

    /// Integer `-value` (`0 - value`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_neg<T: IntOperand<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        self.int_unary(value, name, Builder::build_int_neg)
    }

    /// Float `lhs + rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_add<T: FloatOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.float_binary(lhs, rhs, name, Builder::build_float_add)
    }

    /// Float `lhs - rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_sub<T: FloatOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.float_binary(lhs, rhs, name, Builder::build_float_sub)
    }

    /// Float `lhs * rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_mul<T: FloatOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.float_binary(lhs, rhs, name, Builder::build_float_mul)
    }

    /// Float `lhs / rhs`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_div<T: FloatOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.float_binary(lhs, rhs, name, Builder::build_float_div)
    }

    /// Float `lhs % rhs` (`frem`). Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_rem<T: FloatOperand<'ctx>>(&self, lhs: T, rhs: T, name: &str) -> IrResult<T> {
        self.float_binary(lhs, rhs, name, Builder::build_float_rem)
    }

    /// Float `-value`. Scalar or vector.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_neg<T: FloatOperand<'ctx>>(&self, value: T, name: &str) -> IrResult<T> {
        self.float_unary(value, name, Builder::build_float_neg)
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
    pub fn mulhi_signed(&self, l: Int<'ctx>, m: Int<'ctx>, name: &str) -> IrResult<Int<'ctx>> {
        if l.bits() != 64 || m.bits() != 64 {
            return Err(IrError::shape("mulhi_signed requires i64 operands"));
        }
        let wide = self.ctx.i128_type();
        let l128: Int<'ctx> = self.emit(|b| b.build_int_s_extend(l.llvm(), wide, MULHI_L128))?;
        let m128: Int<'ctx> = self.emit(|b| b.build_int_s_extend(m.llvm(), wide, MULHI_M128))?;
        let prod: Int<'ctx> =
            self.emit(|b| b.build_int_mul(l128.llvm(), m128.llvm(), MULHI_PROD))?;
        let sh = wide.const_int(64, false);
        let hi: Int<'ctx> = self.emit(|b| b.build_right_shift(prod.llvm(), sh, true, MULHI_HI))?;
        self.emit(|b| b.build_int_truncate(hi.llvm(), self.ctx.i64_type(), name))
    }

    /// `cond ? then : els` as an SSA `select` (no branch, both arms already
    /// evaluated). `cond` is an `i1`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn select<V: FromValue<'ctx> + Into<Value<'ctx>>>(
        &self,
        cond: Cond<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<V> {
        typed::same(self.emit(|b| {
            b.build_select(
                cond.as_int().llvm(),
                then.into().llvm(),
                els.into().llvm(),
                name,
            )
        })?)
    }

    /// The smaller of `a` and `b` read with `signedness` — one compare and a
    /// `select`, the shape LLVM canonicalises to its `smin` / `umin`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_min(
        &self,
        signedness: Signedness,
        a: Int<'ctx>,
        b: Int<'ctx>,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let order = IntCmp::Ordered {
            rel: OrderRel::Lt,
            of: signedness,
        };
        let a_first = self.int_compare(order, a, b, name)?;
        self.select(a_first, a, b, name)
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
        self.cond_binary(a, b, name, Builder::build_or)
    }

    /// `!a`, as a predicate.
    ///
    /// Instruction as `xor a, true` — LLVM's spelling for a one-bit negation, and
    /// the reason this is not the integer `not`, which would flip every bit of
    /// a wider value and hand back something no longer a truth.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn cond_not(&self, a: Cond<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        self.emit(|b| b.build_not(a.as_int().llvm(), name))
    }

    /// `a && b`, as a predicate. See [`Self::cond_or`] — same reading, and the
    /// same "both operands are evaluated".
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn cond_and(&self, a: Cond<'ctx>, b: Cond<'ctx>, name: &str) -> IrResult<Cond<'ctx>> {
        self.cond_binary(a, b, name, Builder::build_and)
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
    pub fn blend<V: FromValue<'ctx> + Into<Value<'ctx>>>(
        &self,
        mask: Vector<'ctx>,
        then: V,
        els: V,
        name: &str,
    ) -> IrResult<V> {
        typed::same(
            self.emit(|b| {
                b.build_select(mask.llvm(), then.into().llvm(), els.into().llvm(), name)
            })?,
        )
    }
}
