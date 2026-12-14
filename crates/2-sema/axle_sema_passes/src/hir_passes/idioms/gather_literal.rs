//! A literal vector list whose every lane reads one fixed-size buffer becomes
//! one [`VectorOp::Gather`], and codegen lowers it to the target's gather
//! instruction where the function's tier has one.
//!
//! Entry: the post-check order, after `inline_trivial` has opened the accessors
//! a lane might have called, before the analyses that stamp the buffer's alias
//! class. Exit: each list [`HirExpr::gather_lanes`] accepts is a `Gather` over
//! `[buffer, index₀, …, index₍ₗ₋₁₎]`, its type unchanged, the buffer's constant
//! element count on the call.
//!
//! ## What stays the same
//!
//! Every lane keeps its bounds guard: codegen guards each index against the
//! stamped count, in lane order, before any element is read. The classifier
//! admits only indexes that read no memory, call nothing and cannot abort, so
//! no lane's evaluation can change what another reads or trap before another
//! lane's guard, and the reads may be issued together. A buffer whose count
//! lives only in its header is never rewritten: the call carries a constant,
//! and a header length is not one.
//!
//! ## Which lists it does not reach
//!
//! A lane that calls a function is not a read of a buffer at this stage — the
//! trivial inliner opens only a callee whose whole body is one pure expression —
//! and a lane reading through a raw address has no buffer to name. Both stay the
//! insert chain they were.

use std::iter;

use axle_hir_core::vector::VectorOp;
use axle_hir_core::verdict::HirLenSource;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::query::gather_lanes::GatherLanes;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

/// Rewrite every gather-shaped literal list in every body of `program`.
pub(in crate::hir_passes) fn run(program: &mut HirProgram) {
    let mut pass = GatherLiteral;
    for function in program.iter_rewritable_functions_mut() {
        pass.visit_block(&mut function.body);
    }

    for lambda in &mut program.lambdas {
        pass.visit_block(&mut lambda.body);
    }
}

struct GatherLiteral;

impl GatherLiteral {
    /// `expr` as the gather `lanes` describes: same type, the list's call node
    /// kept so its span and stamps carry over.
    fn rewrite(expr: &mut HirExpr, lanes: GatherLanes) {
        let HirExprKind::Call(call) = &mut expr.kind else {
            return;
        };

        let HirCallTarget::VectorBuiltin { op, .. } = &mut call.target else {
            return;
        };
        *op = VectorOp::Gather;
        call.args = iter::once(lanes.buffer).chain(lanes.indices).collect();
        call.effect
            .set_buffer_len(HirLenSource::Const(u64::from(lanes.element_count.get())));
    }
}

impl HirVisitMut for GatherLiteral {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        walk_hir_expr_mut(self, expr);
        if let Some(lanes) = expr.gather_lanes() {
            Self::rewrite(expr, lanes);
        }
    }
}

#[cfg(test)]
mod tests;
