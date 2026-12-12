//! Cost gate on the random-access unroll boost.
//!
//! The boost copies the loop body `RANDOM_ACCESS_UNROLL_FACTOR` times to put
//! several index-then-load chains in flight. That pays when the chain is most of
//! the body, so three shapes are refused:
//!
//! - **an inner loop**: it is copied whole and still runs its iterations one
//!   after the other, so no chain overlaps. Each level of a nest that took the
//!   factor would also multiply the others.
//! - **a call**: a sequencing point the copies cannot overlap, duplicated by
//!   every copy. A table built from a libm routine is the typical loss.
//! - **a large body**: the chain is a small share of what is copied.
//!
//! All three read the body's own shape, so the verdict does not move when a
//! later pass inlines the loop into a caller.

use axle_common::limits::RANDOM_ACCESS_BOOST_BODY_COST_MAX;

use axle_hir::expr::{HirCallTarget, HirExpr, HirExprKind};
use axle_hir::stmt::{HirBlock, HirStmt};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

/// `true` when copying `body` puts more index-then-load chains in flight than
/// it costs in code.
pub(super) fn body_earns_boost(body: &HirBlock) -> bool {
    BodyShape::of(body).earns_boost()
}

/// What the gate reads off a loop body.
#[derive(Default)]
struct BodyShape {
    /// Statements plus expressions, saturating so a pathological body cannot
    /// wrap back under the bound.
    cost: u32,
    has_call: bool,
    has_inner_loop: bool,
}

impl BodyShape {
    fn of(body: &HirBlock) -> Self {
        let mut shape = Self::default();
        shape.visit_block(body);
        shape
    }

    fn earns_boost(&self) -> bool {
        let is_small = self.cost <= RANDOM_ACCESS_BOOST_BODY_COST_MAX;
        is_small && !self.has_call && !self.has_inner_loop
    }
}

impl HirVisit for BodyShape {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        self.cost = self.cost.saturating_add(1);
        self.has_inner_loop |= stmt.kind.as_loop().is_some();
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.cost = self.cost.saturating_add(1);
        self.has_call |= is_call_site(expr);
        walk_hir_expr(self, expr);
    }
}

/// A SIMD vector builtin lowers to inline vector instructions, so it is not a
/// call site.
fn is_call_site(expr: &HirExpr) -> bool {
    let HirExprKind::Call(call) = &expr.kind else {
        return false;
    };
    !matches!(call.target, HirCallTarget::VectorBuiltin { .. })
}

#[cfg(test)]
#[path = "boost_cost_tests.rs"]
mod tests;
