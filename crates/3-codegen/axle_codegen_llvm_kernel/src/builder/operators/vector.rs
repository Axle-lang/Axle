//! SIMD lane access, and the lane-wise compares.
//!
//! The arithmetic is not here: `add` on lanes is the same door `add` on a
//! scalar takes ([`super::arith`]), generic over
//! [`IntOperand`](crate::builder::IntOperand) so one opcode table serves both. A
//! comparison cannot be, because the two answer different things — a scalar
//! compare is a [`Cond`](crate::builder::Cond), one truth a branch may test, and a
//! lane-wise one is a mask with an `i1` per lane that no branch accepts. Two
//! doors say that; one generic door would have to hide it behind an associated
//! type nobody reads.
//!
//! The rest is what has no scalar counterpart at all: writing a lane, reading
//! one, and permuting two bundles into a third.

use crate::builder::operand_guard::{LANE_TYPE_MISMATCH, OPERAND_TYPES_DIFFER};
use crate::builder::sealed::Wraps;
use crate::builder::{FloatCmp, FnBuilder, Int, IntCmp, IrError, IrResult, Value, Vector};

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Lane-wise integer compare — one `i1` per lane.
    pub fn vector_int_compare(
        &self,
        cmp: IntCmp,
        lhs: Vector<'ctx>,
        rhs: Vector<'ctx>,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        self.require_same_type(lhs, rhs, OPERAND_TYPES_DIFFER)?;
        self.emit(|b| b.build_int_compare(cmp.llvm(), lhs.llvm(), rhs.llvm(), name))
    }

    /// Lane-wise floating-point compare — one `i1` per lane.
    pub fn vector_float_compare(
        &self,
        cmp: FloatCmp,
        lhs: Vector<'ctx>,
        rhs: Vector<'ctx>,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        self.require_same_type(lhs, rhs, OPERAND_TYPES_DIFFER)?;
        self.emit(|b| b.build_float_compare(cmp.llvm(), lhs.llvm(), rhs.llvm(), name))
    }

    /// `vector` with `element` written into lane `index` (`insertelement`).
    pub fn insert_element(
        &self,
        vector: Vector<'ctx>,
        element: impl Into<Value<'ctx>>,
        index: Int<'ctx>,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        let element = element.into();
        let lane = vector.llvm().get_type().get_element_type();
        if element.llvm().get_type() != lane {
            return Err(IrError::shape_detail(
                LANE_TYPE_MISMATCH,
                format!("{} into a lane of {lane}", element.llvm().get_type()),
            ));
        }
        self.emit(|b| b.build_insert_element(vector.llvm(), element.llvm(), index.llvm(), name))
    }

    /// Lane `index` of `vector` (`extractelement`).
    ///
    /// Answers un-narrowed: what a lane holds is the bundle's element type,
    /// which the caller named when it built the bundle and this cannot restate.
    pub fn extract_element(
        &self,
        vector: Vector<'ctx>,
        index: Int<'ctx>,
        name: &str,
    ) -> IrResult<Value<'ctx>> {
        self.emit(|b| b.build_extract_element(vector.llvm(), index.llvm(), name))
    }

    /// `shufflevector left, right, mask` — one bundle whose lanes are picked
    /// out of two by the constant `mask`.
    pub fn shuffle_vector(
        &self,
        left: Vector<'ctx>,
        right: Vector<'ctx>,
        mask: Vector<'ctx>,
        name: &str,
    ) -> IrResult<Vector<'ctx>> {
        self.emit(|b| b.build_shuffle_vector(left.llvm(), right.llvm(), mask.llvm(), name))
    }
}
