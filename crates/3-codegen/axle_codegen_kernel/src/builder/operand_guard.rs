//! The type checks the guarded builder owes its callers before it hands an
//! operation to LLVM.
//!
//! LLVM's own builder does not check that the two operands of an `add` have
//! one type, that a `zext` goes to a wider type, that a `ret` returns what the
//! function declares, or that a call passes what the callee takes: it emits the
//! instruction and the verifier rejects the module later, far from the caller
//! that wrote it (or, with assertions on, the process aborts). Each check here
//! is a refusal **value**, raised before the instruction exists, so a refused
//! call changes nothing.
//!
//! Entry: the operands are already kernel values. Exit: `Ok(())` means LLVM's
//! verifier would accept the operation on type grounds; the `Err` names the
//! refused door.

use inkwell::types::{AnyType, AnyTypeEnum, BasicTypeEnum};

use super::sealed::Wraps;
use super::{FnBuilder, IrError, IrResult, Value};

/// Which way a width cast must go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in crate::builder) enum WidthDirection {
    /// The destination is at least as wide (`zext`, `sext`): the same width is a
    /// no-op LLVM's builder answers with the operand itself, a narrower
    /// destination is a mistake.
    Widening,
    /// The destination is at most as wide (`trunc`): the same width is a no-op the
    /// callers rely on, a wider destination is a mistake.
    Narrowing,
}

/// The two operands of one instruction differ in type.
pub(in crate::builder) const OPERAND_TYPES_DIFFER: &str =
    "operands of one instruction have different types";
/// A width cast goes the wrong way.
pub(in crate::builder) const CAST_WRONG_DIRECTION: &str = "width cast goes the wrong way";
/// A `switch` case differs in type from the scrutinee.
pub(in crate::builder) const SWITCH_CASE_TYPE: &str = "switch case type differs from the scrutinee";
/// An element written into a vector differs from its lane type.
pub(in crate::builder) const LANE_TYPE_MISMATCH: &str = "element type differs from the lane type";
/// A `ret` does not match the function's declared return.
pub(in crate::builder) const RETURN_TYPE_MISMATCH: &str = "return does not match the declared type";
/// A call does not match its callee.
pub(in crate::builder) const CALL_MISMATCH: &str = "call arguments do not match the callee";

impl<'ctx> FnBuilder<'ctx, '_> {
    /// Refuse two values of different LLVM types.
    pub(in crate::builder) fn require_same_type(
        &self,
        a: impl Into<Value<'ctx>>,
        b: impl Into<Value<'ctx>>,
        refused: &'static str,
    ) -> IrResult<()> {
        let (a, b) = (a.into().llvm().get_type(), b.into().llvm().get_type());
        if a == b {
            return Ok(());
        }
        Err(IrError::shape_detail(refused, format!("{a} against {b}")))
    }

    /// Refuse an integer width cast whose destination is on the wrong side of
    /// the source. Lanes are compared by element width.
    pub(in crate::builder) fn require_width_direction(
        &self,
        source: impl Into<Value<'ctx>>,
        destination: impl AnyType<'ctx>,
        direction: WidthDirection,
    ) -> IrResult<()> {
        let from = lane_bits(source.into().llvm().get_type().as_any_type_enum());
        let to = lane_bits(destination.as_any_type_enum());
        let (Some(from), Some(to)) = (from, to) else {
            return Err(IrError::shape(CAST_WRONG_DIRECTION));
        };
        let accepted = match direction {
            WidthDirection::Widening => to >= from,
            WidthDirection::Narrowing => to <= from,
        };
        if accepted {
            return Ok(());
        }
        Err(IrError::shape_detail(
            CAST_WRONG_DIRECTION,
            format!("{direction:?} from {from} to {to} bits"),
        ))
    }
}

/// The bit width of an integer, or of an integer vector's lane.
fn lane_bits(ty: AnyTypeEnum<'_>) -> Option<u32> {
    match ty {
        AnyTypeEnum::IntType(int) => Some(int.get_bit_width()),
        AnyTypeEnum::VectorType(vector) => match vector.get_element_type() {
            BasicTypeEnum::IntType(int) => Some(int.get_bit_width()),
            _ => None,
        },
        _ => None,
    }
}
