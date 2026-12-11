//! Everything the nullability proofs ask of a body, read in one walk.
//!
//! Both proofs, the frame's own and the interprocedural one, are solved on
//! this reading: what each provable local needs, what each direct call
//! passes, and what the returned values need.
//!
//! Entry: a function body. Exit: [`BodyReading`], holding ids only, so the
//! body may be rewritten while the reading is in use.

use std::collections::{HashMap, HashSet};

use axle_hir_core::ids::{FunctionId, LocalId, ParamId};

use axle_hir::expr::{
    CaptureMode, CaptureSource, ExprWrite, HirCallTarget, HirExpr, HirExprKind, HirLValue,
};
use axle_hir::stmt::{HirBlock, HirStmt, HirStmtKind};
use axle_hir::visitor::{walk_hir_expr, walk_hir_stmt, HirVisit};

use axle_sema_kernel::dataflow::conjunctive::Requirements;

use super::value_needs::{Backing, Needs};

/// One direct call of a function, with what each argument needs.
#[derive(Debug)]
pub(super) struct CallNeeds {
    pub(super) callee: FunctionId,
    pub(super) args: Vec<Needs>,
}

/// What one body says about its bindings, its direct calls and its returns.
#[derive(Debug, Default)]
pub(super) struct BodyReading {
    /// The provable locals: introduced by a `let` with an initialiser and
    /// given no value the walk cannot read. Any other local is `MaybeNull`.
    pub(super) locals: Vec<(LocalId, Needs)>,
    pub(super) calls: Vec<CallNeeds>,
    /// What every returned value needs, each `return`'s and the tail's,
    /// joined. A body returning nothing needs nothing: no value leaves it.
    pub(super) returned: Needs,
    /// Whether the body builds a closure, whose captures carry a stamp.
    pub(super) builds_closures: bool,
}

impl BodyReading {
    pub(super) fn of(body: &HirBlock) -> Self {
        let mut scan = Scan::default();
        scan.visit_block(body);
        if let Some(tail) = body.result.as_deref() {
            scan.returned.and_value(tail);
        }
        let Scan {
            values,
            declared,
            opaque,
            calls,
            returned,
            builds_closures,
        } = scan;
        let locals = values
            .into_iter()
            .filter(|(id, _)| declared.contains(id) && !opaque.contains(id))
            .collect();
        BodyReading {
            locals,
            calls,
            returned,
            builds_closures,
        }
    }

    /// The locals proven non-null when exactly `params` are: the greatest
    /// fixpoint, so a rebind cycle seeded by a fresh value stands.
    pub(super) fn non_null_locals(&self, params: &HashSet<ParamId>) -> HashSet<LocalId> {
        let node_of: HashMap<LocalId, usize> = self
            .locals
            .iter()
            .enumerate()
            .map(|(node, (id, _))| (*id, node))
            .collect();
        let local = |id: LocalId| {
            node_of
                .get(&id)
                .map_or(Backing::Unproven, |node| Backing::Node(*node))
        };
        let param = |id: ParamId| {
            if params.contains(&id) {
                Backing::Established
            } else {
                Backing::Unproven
            }
        };

        let mut system = Requirements::over(self.locals.len());
        for (node, (_, needs)) in self.locals.iter().enumerate() {
            needs.post(&mut system, node, local, param);
        }
        self.locals
            .iter()
            .zip(system.holding())
            .filter_map(|((id, _), holds)| holds.then_some(*id))
            .collect()
    }
}

/// The walk behind [`BodyReading::of`].
#[derive(Default)]
struct Scan {
    /// Every value a `let` initialiser or a plain `x = v` stores, joined.
    values: HashMap<LocalId, Needs>,
    /// Locals introduced by a `let` that carries an initialiser.
    declared: HashSet<LocalId>,
    /// Locals given a value the scan cannot read.
    opaque: HashSet<LocalId>,
    calls: Vec<CallNeeds>,
    returned: Needs,
    builds_closures: bool,
}

impl Scan {
    /// A borrowing capture hands the environment the binding itself, which
    /// could then store any value through it; a by-value capture copies.
    fn note_closure(&mut self, expr: &HirExpr) {
        let HirExprKind::Closure(closure) = &expr.kind else {
            return;
        };
        self.builds_closures = true;
        for capture in &closure.captures {
            if let (CaptureSource::Local(id), CaptureMode::Borrow) = (capture.source, capture.mode)
            {
                self.opaque.insert(id);
            }
        }
    }

    /// A plain `x = v` joins `v`; any other write to a local, and `&x`, make
    /// it opaque.
    fn note_write(&mut self, expr: &HirExpr) {
        match (&expr.kind, expr.kind.write()) {
            (HirExprKind::Assign(assign), Some(ExprWrite::Place(HirLValue::Local(id)))) => {
                self.values.entry(*id).or_default().and_value(&assign.value);
            }
            (_, Some(ExprWrite::Place(HirLValue::Local(id)))) => {
                self.opaque.insert(*id);
            }
            (_, Some(ExprWrite::AddrOf(addressed))) => {
                self.opaque.extend(addressed.reads_local());
            }
            (_, Some(ExprWrite::Place(_))) | (_, None) => {}
        }
    }

    fn note_call(&mut self, expr: &HirExpr) {
        let HirExprKind::Call(call) = &expr.kind else {
            return;
        };
        if let HirCallTarget::Function(callee) = call.target {
            self.calls.push(CallNeeds {
                callee,
                args: call.args.iter().map(Needs::of).collect(),
            });
        }
    }
}

impl HirVisit for Scan {
    fn visit_stmt(&mut self, stmt: &HirStmt) {
        match &stmt.kind {
            HirStmtKind::VariableDecl(decl) => match &decl.init {
                Some(init) => {
                    self.declared.insert(decl.local);
                    self.values.entry(decl.local).or_default().and_value(init);
                }
                None => {
                    self.opaque.insert(decl.local);
                }
            },
            HirStmtKind::Return(Some(value)) => self.returned.and_value(value),
            _ => {}
        }
        walk_hir_stmt(self, stmt);
    }

    fn visit_expr(&mut self, expr: &HirExpr) {
        self.note_closure(expr);
        self.note_write(expr);
        self.note_call(expr);
        walk_hir_expr(self, expr);
    }
}

#[cfg(test)]
mod tests {
    use super::super::test_support::{
        all_of, assign, body, declare, fresh, global, null, param, read, stmt,
    };
    use super::*;

    fn params(ids: &[u32]) -> HashSet<ParamId> {
        ids.iter().copied().map(ParamId::new).collect()
    }

    fn locals(ids: &[u32]) -> HashSet<LocalId> {
        ids.iter().copied().map(LocalId::new).collect()
    }

    #[test]
    fn test_body_reading_joins_every_value_a_local_is_given() {
        let reading = BodyReading::of(&body(vec![
            declare(0, read(1)),
            assign(0, param(4)),
            assign(0, fresh()),
        ]));
        assert_eq!(reading.locals, vec![(LocalId::new(0), all_of(&[1], &[4]))]);
    }

    #[test]
    fn test_body_reading_one_unvouched_value_refutes_whatever_else_is_stored() {
        let before = BodyReading::of(&body(vec![declare(0, null()), assign(0, fresh())]));
        let after = BodyReading::of(&body(vec![declare(0, fresh()), assign(0, null())]));
        assert_eq!(before.locals, vec![(LocalId::new(0), Needs::Refuted)]);
        assert_eq!(after.locals, vec![(LocalId::new(0), Needs::Refuted)]);
    }

    #[test]
    fn test_body_reading_a_local_only_assigned_is_not_provable() {
        // No `let` with an initialiser introduces local 0.
        let reading = BodyReading::of(&body(vec![assign(0, fresh())]));
        assert!(reading.locals.is_empty());
    }

    /// Every `return` is joined: one unvouched value refutes the function's
    /// returned value, whatever the others are.
    #[test]
    fn test_body_reading_joins_what_every_return_needs() {
        let returning = |value| stmt(HirStmtKind::Return(Some(value)));
        let proven = BodyReading::of(&body(vec![returning(fresh()), returning(read(4))]));
        let unproven = BodyReading::of(&body(vec![returning(fresh()), returning(global())]));
        assert_eq!(proven.returned, all_of(&[4], &[]));
        assert_eq!(unproven.returned, Needs::Refuted);
    }

    /// A body that returns no value leaves no value to be null.
    #[test]
    fn test_body_reading_of_a_body_returning_nothing_needs_nothing() {
        assert_eq!(BodyReading::of(&body(vec![])).returned, all_of(&[], &[]));
        assert!(!BodyReading::of(&body(vec![])).builds_closures);
    }

    #[test]
    fn test_non_null_locals_follows_a_chain_back_to_its_fresh_seed() {
        let reading = BodyReading::of(&body(vec![
            declare(0, fresh()),
            declare(1, read(0)),
            declare(2, read(1)),
        ]));
        assert_eq!(reading.non_null_locals(&params(&[])), locals(&[0, 1, 2]));
    }

    #[test]
    fn test_non_null_locals_one_refuted_link_drops_everything_after_it() {
        let reading = BodyReading::of(&body(vec![
            declare(0, fresh()),
            declare(1, null()),
            declare(2, read(1)),
            declare(3, read(2)),
        ]));
        assert_eq!(reading.non_null_locals(&params(&[])), locals(&[0]));
    }

    #[test]
    fn test_non_null_locals_reading_an_unprovable_local_is_refuted() {
        // Local 9 has no `let`: nothing this body reads vouches for it.
        let reading = BodyReading::of(&body(vec![declare(0, read(9))]));
        assert!(reading.non_null_locals(&params(&[])).is_empty());
    }

    #[test]
    fn test_non_null_locals_self_rebind_keeps_the_proof() {
        let reading = BodyReading::of(&body(vec![declare(0, fresh()), assign(0, read(0))]));
        assert_eq!(reading.non_null_locals(&params(&[])), locals(&[0]));
    }

    #[test]
    fn test_non_null_locals_parameter_backs_a_local_only_when_it_is_proven() {
        let reading = BodyReading::of(&body(vec![declare(0, param(1)), declare(1, read(0))]));
        assert_eq!(reading.non_null_locals(&params(&[1])), locals(&[0, 1]));
        assert!(reading.non_null_locals(&params(&[])).is_empty());
        assert!(reading.non_null_locals(&params(&[2])).is_empty());
    }
}
