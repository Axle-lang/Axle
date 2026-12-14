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

use std::cmp::Ordering;

use inkwell::builder::Builder;

use crate::builder::operand_guard::WidthDirection;
use crate::builder::sealed::Wraps;
use crate::builder::{
    Float, FloatRepr, FnBuilder, Int, IntOperand, IntRepr, IrError, IrResult, Pointer, PointerRepr,
    Signedness, TypedAs, Value, Vector, VectorRepr,
};

/// What the lane conversions refuse. A lane conversion keeps the lane count,
/// and each door converts between one pair of lane kinds.
const LANE_COUNTS_DIFFER: &str =
    "lane conversion: the operand and the target hold different lane counts";
const LANES_NOT_INT_TO_FLOAT: &str =
    "lanes_int_to_float: the operand lanes are not integers, or the target lanes not floats";
const LANES_NOT_FLOAT: &str = "lanes_float_resize: the operand or the target lanes are not floats";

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
    /// A `ty` narrower than `value` is refused as a value, as the extends
    /// refuse it: the bit-cast fallback would otherwise truncate silently.
    pub fn int_widen(
        &self,
        value: Int<'ctx>,
        ty: IntRepr<'ctx>,
        of: Signedness,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        self.require_width_direction(value, ty.llvm(), WidthDirection::Widening)?;
        let widen = match of {
            Signedness::Signed => Builder::build_int_s_extend_or_bit_cast,
            Signedness::Unsigned => Builder::build_int_z_extend_or_bit_cast,
        };
        self.emit(|b| widen(b, value.llvm(), ty.llvm(), name))
    }

    /// Zero-extend `value` to the wider `ty`. Scalar or lanes.
    pub fn int_z_extend<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
    ) -> IrResult<T> {
        self.int_cast(
            value,
            ty,
            name,
            WidthDirection::Widening,
            Builder::build_int_z_extend,
        )
    }

    /// Sign-extend `value` to the wider `ty`. Scalar or lanes.
    pub fn int_s_extend<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
    ) -> IrResult<T> {
        self.int_cast(
            value,
            ty,
            name,
            WidthDirection::Widening,
            Builder::build_int_s_extend,
        )
    }

    /// Truncate `value` to the narrower `ty`. Scalar or lanes.
    pub fn int_truncate<T: IntOperand<'ctx>>(
        &self,
        value: T,
        ty: T::Repr,
        name: &str,
    ) -> IrResult<T> {
        self.int_cast(
            value,
            ty,
            name,
            WidthDirection::Narrowing,
            Builder::build_int_truncate,
        )
    }

    /// Resize `value` to `ty` in whichever direction the widths call for —
    /// truncate, or extend as `of` reads the value.
    ///
    /// Distinct from the three above, which each assert one direction: reach
    /// for this only where the relative widths are a property of the operands
    /// the emitting site cannot know, never to dodge knowing which way a
    /// conversion goes.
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
    pub fn float_trunc(
        &self,
        value: Float<'ctx>,
        ty: FloatRepr<'ctx>,
        name: &str,
    ) -> IrResult<Float<'ctx>> {
        self.emit(|b| b.build_float_trunc(value.llvm(), ty.llvm(), name))
    }

    /// Extend `value` to the wider float `ty`.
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

    /// Integer lanes read as the float lanes of `ty` (`sitofp` / `uitofp`),
    /// each rounded to nearest as the scalar [`Self::int_to_float`] rounds.
    ///
    /// Refuses lanes of another kind and a different lane count, as values.
    pub fn lanes_int_to_float(
        &self,
        value: Vector<'ctx>,
        ty: VectorRepr<'ctx>,
        of: Signedness,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        let from = value.repr();

        if from.lanes() != ty.lanes() {
            return Err(IrError::shape(LANE_COUNTS_DIFFER));
        }

        if from.element().as_int().is_none() || ty.element().as_float().is_none() {
            return Err(IrError::shape(LANES_NOT_INT_TO_FLOAT));
        }

        let convert = match of {
            Signedness::Signed => Builder::build_signed_int_to_float,
            Signedness::Unsigned => Builder::build_unsigned_int_to_float,
        };
        self.emit(|b| convert(b, value.llvm(), ty.llvm(), name))
    }

    /// Float lanes at the float width of `ty`: `fpext` to a wider one,
    /// `fptrunc` (rounded to nearest) to a narrower one, `value` itself at the
    /// same width.
    ///
    /// Refuses a non-float side and a different lane count, as values.
    pub fn lanes_float_resize(
        &self,
        value: Vector<'ctx>,
        ty: VectorRepr<'ctx>,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        let from = value.repr();

        if from.lanes() != ty.lanes() {
            return Err(IrError::shape(LANE_COUNTS_DIFFER));
        }

        let (Some(from_lane), Some(to_lane)) = (from.element().as_float(), ty.element().as_float())
        else {
            return Err(IrError::shape(LANES_NOT_FLOAT));
        };

        let from_width = from_lane.bits()?.bits();
        let to_width = to_lane.bits()?.bits();
        match to_width.cmp(&from_width) {
            Ordering::Greater => self.emit(|b| b.build_float_ext(value.llvm(), ty.llvm(), name)),
            Ordering::Less => self.emit(|b| b.build_float_trunc(value.llvm(), ty.llvm(), name)),
            Ordering::Equal => Ok(value),
        }
    }

    /// Reinterpret `value` as the integer `ty` (`ptrtoint`).
    pub fn ptr_to_int(
        &self,
        value: Pointer<'ctx>,
        ty: IntRepr<'ctx>,
        name: &str,
    ) -> IrResult<Int<'ctx>> {
        self.emit(|b| b.build_ptr_to_int(value.llvm(), ty.llvm(), name))
    }

    /// Reinterpret `value` as an address of `ty` (`inttoptr`).
    pub fn int_to_ptr(
        &self,
        value: Int<'ctx>,
        ty: PointerRepr<'ctx>,
        name: &str,
    ) -> IrResult<Pointer<'ctx>> {
        self.emit(|b| b.build_int_to_ptr(value.llvm(), ty.llvm(), name))
    }

    /// Re-read `value`'s bits at `ty`, which costs nothing at run time.
    pub fn bit_cast<T: TypedAs<'ctx>>(
        &self,
        value: impl Into<Value<'ctx>>,
        ty: T,
        name: &str,
    ) -> IrResult<T::Value> {
        self.emit_at::<T>(|b| b.build_bit_cast(value.into().llvm(), ty.into().llvm(), name))
    }
}
