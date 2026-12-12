//! `x % (2^k - 1)` on a proven dividend, written as a fold and one subtract.
//!
//! A remainder by a constant `M = 2^k - 1` such as `seed % 2147483647` lowers to
//! a widening multiply by a reciprocal, whose latency sits on the critical path
//! of every generator that feeds its result back into the next draw. Since
//! `2^k == 1 (mod M)`, `x == (x >> k) + (x & M) (mod M)`, and the sum is small
//! enough for one conditional subtract to finish the reduction. The window where
//! that is exact is derived in [`divisor::MersenneDivisor::largest_exact_dividend`].
//!
//! **Entry**: the analyses phase after `range` and its readers, so a `Mod`'s
//! dividend carries the interval `range` proved for it (`DivFacts::lhs_range`).
//! **Exit**: every `Mod` by a Mersenne literal whose dividend is proven inside
//! the exact window, and is small and effect-free, is the fold; every other node
//! is untouched.
//!
//! Which way "conservative" runs: the pass acts on the proof a pass wrote and on
//! nothing else, so a dividend nothing bounded, a signed dividend that may be
//! negative, and a dividend past the window all keep the remainder. A missed
//! fold costs the reciprocal multiply; a wrong one changes a value.
//!
//! It runs after every reader of `range`'s intervals because the rewritten
//! shape is one `range` cannot bound again: the result of the fold carries no
//! interval, where the `%` it replaces is `[0, M - 1]`.

mod dividend;
mod divisor;
mod fold;
#[cfg(test)]
mod tests;

use std::mem;

use axle_diagnostics::{Span, SyntheticReason};
use axle_hir_core::ops::ArithOp;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::{HirProgram, NodeIdAllocator};
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use dividend::Dividend;
use divisor::MersenneDivisor;
use fold::MersenneFold;

/// Entry point: fold every admitted remainder in the program's rewritable
/// bodies.
pub(crate) fn run(program: &mut HirProgram) {
    // Owns the allocator so the synthesised nodes mint fresh ids.
    let mut ids = program.take_node_id_allocator();
    let mut folder = MersenneFolder { ids: &mut ids };
    for function in program.iter_rewritable_functions_mut() {
        folder.visit_block(&mut function.body);
    }
    program.restore_node_id_allocator(ids);
}

struct MersenneFolder<'a> {
    ids: &'a mut NodeIdAllocator,
}

impl HirVisitMut for MersenneFolder<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // Children first: a folded operand is no longer a remainder and so
        // cannot be mistaken for a dividend that may be read repeatedly.
        walk_hir_expr_mut(self, expr);
        self.fold_in_place(expr);
    }
}

impl MersenneFolder<'_> {
    fn fold_in_place(&mut self, expr: &mut HirExpr) {
        let Some(divisor) = Self::admitted_divisor(expr) else {
            return;
        };
        let HirExprKind::ArithBinary(binary) = mem::replace(&mut expr.kind, HirExprKind::Error)
        else {
            return;
        };
        let mut fold = MersenneFold {
            ids: self.ids,
            span: Span::inherited_from(expr.span, SyntheticReason::StrengthReduce),
            ty: expr.ty.clone(),
            divisor,
        };
        let mut folded = fold.build(*binary.lhs);
        // The node keeps its id: a fact recorded against the remainder's result
        // (a call argument's interval) is about the same value.
        folded.id = expr.id;
        folded.span = expr.span;
        *expr = folded;
    }

    /// The divisor to fold by, when `expr` is a `%` the fold is exact for.
    fn admitted_divisor(expr: &HirExpr) -> Option<MersenneDivisor> {
        let HirExprKind::ArithBinary(binary) = &expr.kind else {
            return None;
        };
        if binary.op != ArithOp::Mod {
            return None;
        }
        let kind = expr.ty.int_kind()?;
        let one_type = binary.unified_ty == expr.ty && binary.lhs.ty == expr.ty;
        if !one_type {
            return None;
        }
        let divisor = MersenneDivisor::of_literal(binary.rhs.as_int_literal()?, kind)?;
        let proven = binary.div_facts().lhs_range.value.interval()?;
        let exact = divisor.admits(proven, kind);
        let repeatable = Dividend { expr: &binary.lhs }.can_be_read_repeatedly();
        (exact && repeatable).then_some(divisor)
    }
}
