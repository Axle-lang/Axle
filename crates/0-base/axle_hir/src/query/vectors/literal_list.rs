//! The lanes of a literal vector list: the one gate both gathers start from.
//!
//! Entry: any expression. Exit: the shape and the lane expressions of a call to
//! `LiteralConstruct` that gives every lane of its shape one argument, or
//! `None`. A list with fewer or more arguments is not a whole vector, so
//! neither gather may read it lane by lane.

use axle_hir_core::vector::{VectorOp, VectorShape};

use crate::expr::{HirCallTarget, HirExpr, HirExprKind};

impl HirExpr {
    /// The shape and the lanes of this expression when it is a literal vector
    /// list of exactly the shape's lanes.
    pub(super) fn literal_lanes(&self) -> Option<(VectorShape, &[HirExpr])> {
        let HirExprKind::Call(call) = &self.kind else {
            return None;
        };

        let HirCallTarget::VectorBuiltin { shape, op } = &call.target else {
            return None;
        };

        if *op != VectorOp::LiteralConstruct || call.args.len() != shape.lanes as usize {
            return None;
        }

        Some((*shape, call.args.as_slice()))
    }
}
