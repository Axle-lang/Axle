//! [`Invalidates`] — what a transformation destroys, and the one walk that
//! drops every fact standing on a destroyed proof.
//!
//! # Pipeline role
//!
//! A stamped fact outlives the code that justified it. Hoisting an indexed read
//! out of the loop that guarded it moves the access and leaves the guard behind;
//! the access still says `check = Elided`, and nothing reports that its proof is
//! now somewhere else. That is a miscompile a transformation causes without
//! touching a single field.
//!
//! The defence is declarative. A transformation states what it destroys, and
//! this module drops exactly the facts that rested on it — no more, because an
//! invalidation that discards everything is one no pass can afford to call, and
//! no less, because a fact that survives its proof is the bug.

use super::{PassId, Reason};
use crate::expr::{HirExpr, HirExprKind};
use crate::program::{HirFunction, HirProgram};
use crate::visitor::{walk_hir_expr_mut, walk_hir_function_mut, HirVisitMut};

/// What a transformation destroys.
///
/// One variant per *kind* of proof a transformation can undermine, not one per
/// transformation: the point is that a pass names a small, stable vocabulary and
/// every [`Reason`] is assigned to exactly one entry of it
/// ([`Reason::invalidation_group`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Invalidates {
    /// Nothing — the pass is a pure analysis, and only writes stamps. The
    /// default, and the only variant for which [`invalidate`] does no work.
    #[default]
    Nothing,
    /// The node numbering changes: a subtree is cloned, a body is spliced into
    /// a call site, a template is monomorphised.
    ///
    /// Every table keyed by [`crate::HirNodeId`] is dead — its entries either
    /// describe nodes the clone does not have, or name ids that now belong to
    /// other nodes. So is every fact whose stamping pass reasons over node
    /// identity ([`PassId::survives_renumbering`]).
    NodeNumbering,
    /// The control structure changes: a hoist, a fusion, an unrolling, a
    /// re-ordering. Anything proved by where a guard, a precheck or a loop edge
    /// sits no longer follows.
    ControlFlow,
    /// A binding is reassigned or reused, so it no longer holds the value or the
    /// buffer a fact described.
    BindingIdentity,
    /// A class's fields or their offsets change, so anything derived from the
    /// layout — a physical index, a size, an element's teardown — no longer
    /// describes the type.
    Layout,
}

/// Whether `what` destroys a fact stamped by `by` under `why`.
///
/// Two independent grounds, and either is enough: the rule belongs to the group
/// being invalidated, or the numbering changed under a pass whose reasoning was
/// about node identity in the first place.
pub(super) fn destroys(what: Invalidates, by: PassId, why: Reason) -> bool {
    if what == Invalidates::Nothing {
        return false;
    }
    why.invalidation_group() == what
        || (what == Invalidates::NodeNumbering && !by.survives_renumbering())
}

/// Drop every fact in `program` that `what` destroys, back to its conservative
/// default.
///
/// Called by a transformation to declare what it just did. Cheap and total: one
/// walk, and a fact whose rule survives `what` is left exactly as it was — which
/// is the half that makes the mechanism usable, because a pass that had to
/// discard every stamp would simply never call it.
pub fn invalidate(program: &mut HirProgram, what: Invalidates) {
    if what == Invalidates::Nothing {
        return;
    }
    if what == Invalidates::NodeNumbering {
        clear_node_keyed_tables(program);
    }
    let mut walk = Invalidator { what };
    walk.visit_program(program);
}

/// Empty every side table addressed by [`crate::HirNodeId`].
///
/// Not a precaution: a renumbering leaves each of these holding entries that
/// name nodes which no longer exist, beside ids that have been reissued to
/// unrelated nodes. Reading one afterwards is not "a stale optimisation" — it is
/// a guard dropped on a division that can fault, a bounds branch skipped on an
/// access nothing proved, a constructor invoked over an object a splice already
/// built. Emptying them costs the optimisations they carried and nothing else.
fn clear_node_keyed_tables(program: &mut HirProgram) {
    program.cold_if_arms.clear();
    program.tail_call_sites.clear();
    program.inlined_ctor_sites.clear();
    program.div_guard_safe.clear();
    program.loop_invariant_divisors.clear();
    program.nonneg_values.clear();
    program.assume_suppressed.clear();
    program.discharged_faults.clear();
    program.call_interface_facts.clear();
    program.call_site_unwind_cleanups.clear();
}

/// The walk that visits every node carrying a [`super::Stamped`] field.
struct Invalidator {
    what: Invalidates,
}

impl HirVisitMut for Invalidator {
    fn visit_function(&mut self, function: &mut HirFunction) {
        function.returns_fresh_alloc.invalidated_by(self.what);
        walk_hir_function_mut(self, function);
    }

    fn visit_expr(&mut self, expr: &mut HirExpr) {
        // A sequence of `if let`s rather than one `match`: this is a *filter*
        // over the handful of node kinds that hold a stamped fact, not a
        // dispatcher whose exhaustiveness is a contract. A `match` here would
        // have to enumerate every expression kind to say "this one carries
        // nothing", and its wildcard arm is denied workspace-wide precisely so
        // that real dispatchers cannot grow one.
        // An unstamped operation holds no plan; allocating one to write the
        // default into would defeat the point of boxing it.
        if let HirExprKind::ArithBinary(a) = &mut expr.kind {
            if let Some(div) = a.div.as_mut() {
                div.guard.invalidated_by(self.what);
                div.lhs_range.invalidated_by(self.what);
                div.rhs_range.invalidated_by(self.what);
            }
        }
        // An unstamped call holds no `site`, so there is nothing to reset —
        // and allocating one to write defaults into would be the opposite of
        // why it is boxed.
        if let HirExprKind::Call(c) = &mut expr.kind {
            if let Some(site) = c.effect.site.as_mut() {
                site.fault.invalidated_by(self.what);
                for r in &mut site.arg_ranges {
                    r.invalidated_by(self.what);
                }
            }
        }
        walk_hir_expr_mut(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use axle_diagnostics::Span;
    use axle_sema_kernel::interval::Interval;

    use super::*;
    use crate::expr::CallEffect;
    use crate::expr::HirArithBinary;
    use crate::expr::HirCallExpr;
    use crate::expr::HirCallTarget;
    use crate::ids::{FunctionId, HirNodeId};
    use crate::ops::ArithOp;
    use crate::stamp::Stamped;
    use crate::stmt::{HirBlock, HirStmt, HirStmtKind};
    use crate::ty::HirType;
    use crate::verdict::DivFacts;
    use crate::verdict::{CallFaultDisposition, DivGuard};

    fn int(id: u32) -> HirExpr {
        HirExpr::new(
            HirNodeId::new(id),
            Span::dummy(),
            HirType::I32,
            HirExprKind::IntLiteral(1),
        )
    }

    /// `a / b` whose guard was proved by a dominating comparison — a
    /// control-flow-derived rule.
    fn program_with_a_guard_derived_division() -> HirProgram {
        let div = HirExpr::new(
            HirNodeId::new(10),
            Span::dummy(),
            HirType::I32,
            HirExprKind::ArithBinary(HirArithBinary {
                op: ArithOp::Div,
                lhs: Box::new(int(1)),
                rhs: Box::new(int(2)),
                unified_ty: HirType::I32,
                signedness: Default::default(),
                div: Some(Box::new(DivFacts {
                    guard: Stamped::new(
                        DivGuard::ProvenPositiveDivisor,
                        PassId::DivGuard,
                        Reason::DominatingGuard,
                    ),
                    ..Default::default()
                })),
            }),
        );
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(div), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });
        p
    }

    fn first_div_guard(p: &HirProgram) -> Stamped<DivGuard> {
        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::ArithBinary(a) = &e.kind else {
            unreachable!("the fixture expression is an arithmetic binary");
        };
        a.div_facts().guard
    }

    #[test]
    fn test_invalidate_nothing_leaves_every_fact_standing() {
        let mut p = program_with_a_guard_derived_division();
        invalidate(&mut p, Invalidates::Nothing);
        assert_eq!(*first_div_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    #[test]
    fn test_invalidate_control_flow_drops_a_guard_derived_fact() {
        // The miscompile this closes: a division hoisted away from the guard
        // that made its elision sound, still claiming the elision.
        let mut p = program_with_a_guard_derived_division();
        invalidate(&mut p, Invalidates::ControlFlow);
        assert_eq!(
            first_div_guard(&p),
            Stamped::conservative(DivGuard::Checked)
        );
    }

    #[test]
    fn test_invalidate_layout_leaves_a_guard_derived_fact_alone() {
        // The half that makes invalidation usable: a group that resets facts
        // outside it is indistinguishable from discarding everything, and no
        // pass would pay that.
        let mut p = program_with_a_guard_derived_division();
        invalidate(&mut p, Invalidates::Layout);
        assert_eq!(*first_div_guard(&p), DivGuard::ProvenPositiveDivisor);
    }

    #[test]
    fn test_invalidate_node_numbering_empties_every_node_keyed_table() {
        let mut p = HirProgram::new();
        p.div_guard_safe.insert(HirNodeId::new(1));
        p.loop_invariant_divisors.insert(HirNodeId::new(1));
        p.discharged_faults.insert(HirNodeId::new(1));
        p.inlined_ctor_sites.insert(HirNodeId::new(1));
        p.assume_suppressed.insert(HirNodeId::new(1));
        p.tail_call_sites.insert(HirNodeId::new(1));
        p.nonneg_values.insert(HirNodeId::new(1), Interval::top());
        p.call_site_unwind_cleanups
            .insert(HirNodeId::new(1), Vec::new());

        invalidate(&mut p, Invalidates::NodeNumbering);

        assert!(p.div_guard_safe.is_empty());
        assert!(p.loop_invariant_divisors.is_empty());
        assert!(p.discharged_faults.is_empty());
        assert!(p.inlined_ctor_sites.is_empty());
        assert!(p.assume_suppressed.is_empty());
        assert!(p.tail_call_sites.is_empty());
        assert!(p.nonneg_values.is_empty());
        assert!(p.call_site_unwind_cleanups.is_empty());
    }

    #[test]
    fn test_invalidate_control_flow_keeps_the_node_keyed_tables() {
        // Restructuring control flow does not renumber anything, so a table
        // entry still names the node it was minted for.
        let mut p = HirProgram::new();
        p.div_guard_safe.insert(HirNodeId::new(1));
        invalidate(&mut p, Invalidates::ControlFlow);
        assert_eq!(p.div_guard_safe.len(), 1);
    }

    #[test]
    fn test_invalidate_node_numbering_drops_a_call_fault_stamped_by_a_site_keyed_pass() {
        // `Relational` reasons about one call site; a clone of that call was
        // never examined, so its discharge has to fall back to fail-closed.
        let call = HirExpr::new(
            HirNodeId::new(20),
            Span::dummy(),
            HirType::I32,
            HirExprKind::Call(HirCallExpr {
                target: HirCallTarget::Function(FunctionId::new(0)),
                args: vec![],
                callee_span: Span::dummy(),
                effect: {
                    let mut e = CallEffect::default();
                    e.site_mut().fault = Stamped::new(
                        CallFaultDisposition::DischargedByRelation,
                        PassId::Relational,
                        Reason::RelationalUpperAndLower,
                    );
                    e
                },
            }),
        );
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "f".into(),
            body: HirBlock::new(
                vec![HirStmt::new(HirStmtKind::Expression(call), Span::dummy())],
                Span::dummy(),
            ),
            ..Default::default()
        });

        invalidate(&mut p, Invalidates::NodeNumbering);

        let HirStmtKind::Expression(e) = &p.functions[0].body.stmts[0].kind else {
            unreachable!("the fixture body is one expression statement");
        };
        let HirExprKind::Call(c) = &e.kind else {
            unreachable!("the fixture expression is a call");
        };
        assert_eq!(c.effect.fault(), CallFaultDisposition::MayFault);
    }

    #[test]
    fn test_invalidate_reaches_a_function_level_fact() {
        let mut p = HirProgram::new();
        p.push_function(HirFunction {
            name: "make".into(),
            returns_fresh_alloc: Stamped::new(
                true,
                PassId::DropInsertion,
                Reason::EveryReturnPathFreshAlloc,
            ),
            ..Default::default()
        });
        invalidate(&mut p, Invalidates::ControlFlow);
        assert!(!*p.functions[0].returns_fresh_alloc);
        // And an unrelated group leaves it standing.
        p.functions[0].returns_fresh_alloc = Stamped::new(
            true,
            PassId::DropInsertion,
            Reason::EveryReturnPathFreshAlloc,
        );
        invalidate(&mut p, Invalidates::Layout);
        assert!(*p.functions[0].returns_fresh_alloc);
    }
}
