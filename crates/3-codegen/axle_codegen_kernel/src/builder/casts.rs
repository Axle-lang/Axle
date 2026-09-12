//! Moving a value between representations: widths, signedness, float radix,
//! and the pointer/integer boundary.
//!
//! One family because the question is one — *what does this value become at
//! another type* — and splitting it by operand kind is what put a `bit_cast`
//! and a `ptr_to_int` in two files.
//!
//! Every one of them names the destination representation, and the three that
//! are generic over [`IntOperand`] name it at the operand's own kind: lanes
//! widen to lanes, and a scalar type in that position does not compile.

use inkwell::builder::Builder;

use super::sealed::Wraps;
use super::{
    Float, FloatRepr, FnBuilder, Int, IntOperand, IntRepr, IrResult, Pointer, PointerRepr,
    Signedness, TypedAs, Value,
};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// `value` at `ty` when `ty` is wider, and `value` unchanged when it is
    /// already that wide. `of` says what fills the new high bits.
    ///
    /// The door for a width that is a *lower bound* — an ABI taking `i64` fed
    /// by a source value whose width the front end chose. Reach for
    /// [`Self::int_z_extend`] / [`Self::int_s_extend`] instead wherever the
    /// widths are known to differ: those assert the direction, and an assertion
    /// that holds is worth more than a no-op that hides a wrong width.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_widen(
        &self,
        value: Int<'ctx>,
        ty: IntRepr<'ctx>,
        of: Signedness,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let widen = match of {
            Signedness::Signed => Builder::build_int_s_extend_or_bit_cast,
            Signedness::Unsigned => Builder::build_int_z_extend_or_bit_cast,
        };
        self.emit(|b| widen(b, value.llvm(), ty.llvm(), name))
    }

    /// Zero-extend `value` to the wider `ty`. Scalar or lanes.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_z_extend<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
    ) -> IrResult<T> {
        self.int_cast(value, ty, name, Builder::build_int_z_extend)
    }

    /// Sign-extend `value` to the wider `ty`. Scalar or lanes.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_s_extend<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
    ) -> IrResult<T> {
        self.int_cast(value, ty, name, Builder::build_int_s_extend)
    }

    /// Truncate `value` to the narrower `ty`. Scalar or lanes.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_truncate<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
    ) -> IrResult<T> {
        self.int_cast(value, ty, name, Builder::build_int_truncate)
    }

    /// Resize `value` to `ty` in whichever direction the widths call for —
    /// truncate, or extend as `of` reads the value.
    ///
    /// Distinct from the three above, which each assert one direction: reach
    /// for this only where the relative widths are a property of the operands
    /// the emitting site cannot know, never to dodge knowing which way a
    /// conversion goes.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_resize(
        &self,
        value: Int<'ctx>,
        ty: IntRepr<'ctx>,
        of: Signedness,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        let is_signed = of == Signedness::Signed;
        self.emit(|b| b.build_int_cast_sign_flag(value.llvm(), ty.llvm(), is_signed, name))
    }

    /// Truncate `value` to the narrower float `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_trunc(
        &self,
        value: Float<'ctx>,
        ty: FloatRepr<'ctx>,
        name: &str,
    ) -> IrResult<Float<'ctx>> {
        self.emit(|b| b.build_float_trunc(value.llvm(), ty.llvm(), name))
    }

    /// Extend `value` to the wider float `ty`.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn float_ext(
        &self,
        value: Float<'ctx>,
        ty: FloatRepr<'ctx>,
        name: &str,
    ) -> IrResult<Float<'ctx>> {
        self.emit(|b| b.build_float_ext(value.llvm(), ty.llvm(), name))
    }

    /// `value` read as a float of `ty`, `of` saying how the bits are read
    /// (`sitofp` / `uitofp`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_to_float(
        &self,
        value: Int<'ctx>,
        ty: FloatRepr<'ctx>,
        of: Signedness,
        name: &str,
    ) -> IrResult<Float<'ctx>> {
        let convert = match of {
            Signedness::Signed => Builder::build_signed_int_to_float,
            Signedness::Unsigned => Builder::build_unsigned_int_to_float,
        };
        self.emit(|b| convert(b, value.llvm(), ty.llvm(), name))
    }

    /// Reinterpret `value` as the integer `ty` (`ptrtoint`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn ptr_to_int(
        &self,
        value: Pointer<'ctx>,
        ty: IntRepr<'ctx>,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        self.emit(|b| b.build_ptr_to_int(value.llvm(), ty.llvm(), name))
    }

    /// Reinterpret `value` as an address of `ty` (`inttoptr`).
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn int_to_ptr(
        &self,
        value: Int<'ctx>,
        ty: PointerRepr<'ctx>,
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        self.emit(|b| b.build_int_to_ptr(value.llvm(), ty.llvm(), name))
    }

    /// Re-read `value`'s bits at `ty`, which costs nothing at run time.
    ///
    /// # Errors
    /// Propagates an inkwell [`BuilderError`](inkwell::builder::BuilderError).
    pub fn bit_cast<T: TypedAs<'ctx>>(
        &self,
        value: impl Into<Value<'ctx>>,
        ty: T,
        name: &str,
    ) -> IrResult<T::Value> {
        self.emit_at::<T>(|b| b.build_bit_cast(value.into().llvm(), ty.into().llvm(), name))
    }
}
