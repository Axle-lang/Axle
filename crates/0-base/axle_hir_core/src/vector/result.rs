//! The type a vector operation evaluates to over a shape.
//!
//! Entry: an operation and the shape of its receiver. Exit: the type lowering
//! stamps on the call and the auto-vectoriser gives the nodes it builds.

use super::op::VectorOp;
use super::shape::VectorShape;
use crate::ty::HirType;

impl VectorOp {
    /// The type a call to this builtin over `shape` evaluates to.
    ///
    /// The one table of per-op result shape: lowering stamps the call type
    /// from it and the auto-vectoriser types the nodes it builds from it, so
    /// the stamped type and the emitted instruction cannot come apart.
    ///
    /// A lane-wise comparison answers the integer-mask shape — for float
    /// lanes the bit-equivalent integer vector (`f32xN` → `i32xN`) — because a
    /// `sext` into a float vector is illegal IR.
    pub fn result_type(self, shape: VectorShape) -> HirType {
        match self {
            VectorOp::Splat
            | VectorOp::Load
            | VectorOp::Fma
            | VectorOp::Select
            | VectorOp::Shuffle
            | VectorOp::LiteralConstruct
            | VectorOp::Gather
            | VectorOp::GatherAddresses
            | VectorOp::LoadInterleaved { .. }
            | VectorOp::Insert => shape.vec(),
            VectorOp::Eq | VectorOp::Lt | VectorOp::Gt => shape.integer_mask().vec(),
            VectorOp::Sum | VectorOp::Max | VectorOp::Min | VectorOp::Extract => {
                shape.elem.to_hir_type()
            }
            VectorOp::LaneMin
            | VectorOp::LaneMax
            | VectorOp::Abs
            | VectorOp::AddSaturating
            | VectorOp::SubSaturating
            | VectorOp::MulHigh
            | VectorOp::LeadingZeros
            | VectorOp::PopCount
            | VectorOp::Sqrt
            | VectorOp::Floor
            | VectorOp::Ceil
            | VectorOp::Trunc
            | VectorOp::Round => shape.vec(),
            VectorOp::Convert { to } | VectorOp::Saturate { to } => {
                VectorShape::new(to, shape.lanes).vec()
            }
            VectorOp::Reinterpret { to } => to.vec(),
            VectorOp::Permute { lanes } => VectorShape::new(shape.elem, lanes).vec(),
            // A shape with no pair sums never passes sema's `dotPairs` check; the
            // operand shape stands in so a recovery node still has a type.
            VectorOp::DotPairs => shape.pair_sums().unwrap_or(shape).vec(),
            VectorOp::Store | VectorOp::StoreCompressed => HirType::Unit,
            VectorOp::Movemask | VectorOp::EqMovemask => match shape.mask_word_is_wide() {
                true => HirType::I64,
                false => HirType::I32,
            },
        }
    }
}
