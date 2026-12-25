//! Project the relational width witness onto the narrowing casts it justifies.
//!
//! Entry: the node-id set [`solve`](super::read_solved::solve) harvested — every call whose index
//! argument was reached through `size_ctx`'s width-gated narrowing peel *and*
//! whose `0 <= i < ContainerSize(recv)` obligation the dataflow discharged.
//! Exit: the truncation inside that argument carrying
//! [`NarrowingFit::SignedValue`], which `narrowing_roundtrip` reads to drop the
//! surrounding `sext (trunc x)` from the tree, and which codegen emits as
//! `trunc nsw` wherever a truncation remains.
//!
//! # The premise, and why it is already paid for
//!
//! The chain is `0 <= X` (the κ0 edge), `X < ContainerSize(recv)` (the
//! difference relation), `ContainerSize(recv) <= 2^(w-1) - 1` (the declared
//! return width of the container's own `.size()` accessor,
//! [`SizeCtx::size_ceiling`](crate::hir_analyses::relational::interproc::size_ctx)), and `TP >= w` (the gate the peel
//! already applied). Together: `0 <= X <= 2^(TP-1) - 1`, so `sext(trunc X to
//! iTP) == X`.
//!
//! The third link is the one worth stating plainly, because what it rests on
//! is a fact about the **value the accessor hands back**, not about the
//! container: `size()` is declared `i32`, so the number the index is bounded by
//! is at most `i32::MAX` — whatever the field behind it holds, and whatever the
//! accessor does to reach it. The claim this pass stamps is `X <= 2^(TP-1) - 1`,
//! and `X < size()` (discharged above) together with that declared width is the
//! whole of it.
//!
//! What would need more — and what this pass therefore does **not** lean on — is
//! the further equation `size() == the container's true length`. A truncating
//! accessor over an `i64` field (`ArrayList.len`) reports a size that need not be
//! the length, and *that* equation is what `size_ctx` costs: every
//! `BoundsCheckPolicy::Elided` stamped on a `ContainerSize`-seeded guard already
//! rests on it. That is the engine's own accepted risk, and it is a separate
//! one: withdrawing the witness here would cost the fold and remove no
//! unsoundness, the guard the value came through having been elided on the same
//! equation.
//!
//! Cases excluded, by construction rather than by filter: a class with no
//! recognised length accessor has no `size_bits` entry, so the gate is `None`
//! and nothing is peeled; a call whose target does not resolve produces no
//! record; and a truncation anywhere other than the index slot of a discharged
//! bounded-accessor call is never in the set. That last exclusion is what keeps
//! a deliberately lossy truncation — `hashString(key) as i32`, whose whole
//! purpose is to discard the high bits — from ever being stamped.
//!
//! # Why the node and not only the set
//!
//! `fault_lower` splices bodies and `refresh_subtree_ids` renumbers, so a
//! `HirNodeId`-keyed side table
//! either loses the witness or inherits one minted for an unrelated call. A
//! field rides the node — including through the retarget that turns
//! `recv.set(i as i32, v)` into a raw indexed store, which moves the very cast
//! this witness is about.

use std::collections::HashSet;

use axle_hir_core::ids::HirNodeId;
use axle_hir_core::ops::CastKind;
use axle_hir_core::stamp::Reason;

use axle_hir::expr::{HirExpr, HirExprKind};
use axle_hir::program::HirProgram;
use axle_hir::visitor::{walk_hir_expr_mut, HirVisitMut};

use axle_sema_decisions::{record, Decision, Outcome, Subject};

use super::bridged_access::BRIDGED_INDEX_POSITION;
use crate::hir_analyses::relational;

/// Stamp [`NarrowingFit::SignedValue`] on the index-argument truncation of
/// every call in `width_fit`.
///
/// Refines rather than assigns: `range` owns the value-premise verdict and
/// rewrites it every round. Both passes write through the `HirCastExpr` doors
/// (`refine_width_fit` here, `settle_value_fit` there), which hold the
/// who-wins rule; a negative answer written here would re-open that conflict.
pub(crate) fn stamp(program: &mut HirProgram, width_fit: &HashSet<HirNodeId>) {
    if width_fit.is_empty() {
        return;
    }
    let mut w = WidthStamper { width_fit };
    for f in program.iter_user_functions_mut() {
        w.visit_block(&mut f.body);
    }
}

struct WidthStamper<'a> {
    width_fit: &'a HashSet<HirNodeId>,
}

impl WidthStamper<'_> {
    /// The index-argument truncation of a `width_fit` call, when `expr` is one.
    fn index_truncation<'e>(&self, expr: &'e mut HirExpr) -> Option<&'e mut HirExpr> {
        if !self.width_fit.contains(&expr.id) {
            return None;
        }
        let HirExprKind::Call(call) = &mut expr.kind else {
            return None;
        };
        // The index slot is the position `solve` posed the bridge obligation
        // about and read the narrowing peel from.
        let arg = call.args.get_mut(BRIDGED_INDEX_POSITION)?;
        let is_truncation =
            matches!(&arg.kind, HirExprKind::Cast(c) if c.kind == CastKind::IntTruncation);
        is_truncation.then_some(arg)
    }
}

impl HirVisitMut for WidthStamper<'_> {
    fn visit_expr(&mut self, expr: &mut HirExpr) {
        if let Some(arg) = self.index_truncation(expr) {
            let id = arg.id;
            if let HirExprKind::Cast(cast) = &mut arg.kind {
                cast.refine_width_fit();
            }
            record(move || Decision {
                pass: relational::PASS_NAME,
                function: None,
                node: Some(id),
                subject: Subject::NarrowingWidth,
                outcome: Outcome::Applied(Reason::ContainerWidthBound),
                detail: "index of a discharged bounded call, peeled under the \
                         receiver's size width"
                    .to_string(),
            });
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use std::iter;

    use axle_diagnostics::Span;
    use axle_hir_core::ids::FunctionId;
    use axle_hir_core::stamp::{PassId, Stamped};
    use axle_hir_core::ty::HirType;
    use axle_hir_core::verdict::NarrowingFit;

    use axle_hir::expr::{HirCallExpr, HirCallTarget, HirCastExpr};
    use axle_hir::program::HirFunction;
    use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};

    use super::*;

    fn i64_expr(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::IntLiteral(3),
        )
    }

    /// `recv.m(recv, <inner> as i32)` at node `id` — argument 1 is the
    /// narrowing cast the stamper targets.
    fn call_with_narrowing_index(id: u32, kind: CastKind) -> HirExpr {
        let cast = HirExpr::new(
            HirNodeId::new(id + 100),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Cast(HirCastExpr {
                expr: Box::new(i64_expr(id + 200)),
                to: HirType::I32,
                kind,
                narrowing_fit: Stamped::default(),
                signedness: Default::default(),
            }),
        );
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I64,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![i64_expr(id + 300), cast],
                callee_span: Span::dummy(),
                effect: Default::default(),
            }),
        )
    }

    fn program_with(calls: Vec<HirExpr>) -> HirProgram {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                calls
                    .into_iter()
                    .map(|c| HirStmt::new(HirStmtKind::Expression(c), Span::dummy()))
                    .collect(),
                Span::dummy(),
            ),
            span: Span::dummy(),
            ..Default::default()
        });
        p
    }

    fn fits(p: &HirProgram) -> Vec<NarrowingFit> {
        p.functions[0]
            .body
            .stmts
            .iter()
            .map(|s| {
                let HirStmtKind::Expression(e) = &s.kind else {
                    unreachable!("the fixture body is expression statements");
                };
                let HirExprKind::Call(c) = &e.kind else {
                    unreachable!("the fixture expressions are calls");
                };
                let HirExprKind::Cast(cast) = &c.args[1].kind else {
                    unreachable!("argument 1 of the fixture is a cast");
                };
                cast.narrowing_fit.value
            })
            .collect()
    }

    /// A call in the set gets the witness; the call beside it, outside the set,
    /// keeps the default — so a stamper that wrote every truncation fails here.
    #[test]
    fn test_stamp_marks_only_the_calls_the_set_names() {
        let mut p = program_with(vec![
            call_with_narrowing_index(10, CastKind::IntTruncation),
            call_with_narrowing_index(11, CastKind::IntTruncation),
        ]);
        stamp(&mut p, &iter::once(HirNodeId::new(10)).collect());
        assert_eq!(
            fits(&p),
            vec![NarrowingFit::SignedValue, NarrowingFit::Unknown]
        );
    }

    /// The witness names the pass and the premise, so a dump distinguishes it
    /// from `range`'s value-premise verdict — which is what
    /// `range::carry::narrowing_fit`'s who-wins rule keys on.
    #[test]
    fn test_stamp_records_the_width_premise_as_its_reason() {
        let mut p = program_with(vec![call_with_narrowing_index(10, CastKind::IntTruncation)]);
        stamp(&mut p, &iter::once(HirNodeId::new(10)).collect());
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        let HirExprKind::Cast(cast) = &c.args[1].kind else {
            unreachable!("argument 1 of the fixture is a cast");
        };
        assert_eq!(cast.narrowing_fit.by, PassId::Relational);
        assert_eq!(cast.narrowing_fit.why, Reason::ContainerWidthBound);
    }

    /// A widening cast in the index slot is not a truncation, so there is
    /// nothing to witness — the guard against stamping a cast whose `nsw` would
    /// be meaningless on a node the set happens to name.
    #[test]
    fn test_stamp_leaves_a_non_truncating_cast_alone() {
        let mut p = program_with(vec![call_with_narrowing_index(10, CastKind::IntWidening)]);
        stamp(&mut p, &iter::once(HirNodeId::new(10)).collect());
        assert_eq!(fits(&p), vec![NarrowingFit::Unknown]);
    }
}
